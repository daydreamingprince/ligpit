//! Route handlers for the Phone Snap local server.

use super::crypto::{hex_decode, hex_encode};
use super::protocol::PIECE_PLAIN_MAX;
use super::session::Session;
use super::types::SnapError;
use serde::Deserialize;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Duration;

fn json_response(body: String) -> (u16, &'static str, Vec<u8>) {
    (200, "application/json", body.into_bytes())
}

fn error_status(error: SnapError) -> u16 {
    match error {
        SnapError::WrongProof => 403,
        SnapError::AlreadyPaired => 409,
        SnapError::Unauthorized => 401,
        SnapError::Expired | SnapError::Stopped | SnapError::TooManyAttempts => 410,
        SnapError::TooLarge | SnapError::TooManyPixels => 413,
        SnapError::TooManyPhotos | SnapError::SessionFull => 429,
        SnapError::UnsupportedType => 415,
        _ => 400,
    }
}

fn error_response(error: SnapError) -> (u16, &'static str, Vec<u8>) {
    let code = match error {
        SnapError::WrongProof => "wrong_proof",
        SnapError::AlreadyPaired => "already_paired",
        SnapError::Unauthorized => "unauthorized",
        SnapError::Expired => "expired",
        SnapError::Stopped => "stopped",
        SnapError::TooManyAttempts => "too_many_attempts",
        SnapError::TooLarge => "too_large",
        SnapError::TooManyPixels => "too_many_pixels",
        SnapError::TooManyPhotos => "too_many_photos",
        SnapError::SessionFull => "session_full",
        SnapError::UnsupportedType => "unsupported_type",
        _ => "bad_request",
    };
    (
        error_status(error),
        "application/json",
        format!("{{\"error\":\"{code}\"}}").into_bytes(),
    )
}

pub(crate) fn handle_hello_challenge(session: &Mutex<Session>) -> (u16, &'static str, Vec<u8>) {
    let mut guard = session.lock().unwrap_or_else(|p| p.into_inner());
    match guard.server_random() {
        Ok(random) => json_response(format!("{{\"s\":\"{}\"}}", hex_encode(&random))),
        Err(error) => error_response(error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HelloRequest {
    c: String,
    proof: String,
}

pub(crate) fn handle_hello_proof(
    session: &Mutex<Session>,
    peer: IpAddr,
    body: &[u8],
) -> (u16, &'static str, Vec<u8>) {
    let Ok(request) = serde_json::from_slice::<HelloRequest>(body) else {
        return error_response(SnapError::BadRequest);
    };
    let (Ok(phone_random), Ok(proof)) = (
        super::crypto::decode_fixed::<32>(&request.c),
        super::crypto::decode_fixed::<32>(&request.proof),
    ) else {
        return error_response(SnapError::BadRequest);
    };
    let mut guard = session.lock().unwrap_or_else(|p| p.into_inner());
    match guard.verify_hello_from(peer, &phone_random, &proof) {
        Ok(server_proof) => {
            json_response(format!("{{\"proof\":\"{}\"}}", hex_encode(&server_proof)))
        }
        Err(error) => error_response(error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PieceRequest {
    upload: String,
    index: u32,
    data: String,
}

pub(crate) fn handle_piece(session: &Mutex<Session>, body: &[u8]) -> (u16, &'static str, Vec<u8>) {
    let Ok(request) = serde_json::from_slice::<PieceRequest>(body) else {
        return error_response(SnapError::BadRequest);
    };
    let Ok(upload_id) = super::crypto::decode_fixed::<16>(&request.upload) else {
        return error_response(SnapError::BadRequest);
    };
    let Ok(sealed) = hex_decode(&request.data) else {
        return error_response(SnapError::BadRequest);
    };
    if sealed.len() > PIECE_PLAIN_MAX + 16 {
        return error_response(SnapError::TooLarge);
    }
    let mut guard = session.lock().unwrap_or_else(|p| p.into_inner());
    match guard.open_piece(&upload_id, request.index, &sealed) {
        Ok(reply) => json_response(format!("{{\"sealed\":\"{}\"}}", hex_encode(&reply))),
        Err(error) => error_response(error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DoneRequest {
    upload: String,
}

const DONE_POLL: Duration = Duration::from_millis(10);

pub(crate) async fn handle_done(
    session: &Mutex<Session>,
    body: &[u8],
) -> (u16, &'static str, Vec<u8>) {
    let Ok(request) = serde_json::from_slice::<DoneRequest>(body) else {
        return error_response(SnapError::BadRequest);
    };
    let Ok(upload_id) = super::crypto::decode_fixed::<16>(&request.upload) else {
        return error_response(SnapError::BadRequest);
    };
    let mut waited = false;
    let pending = loop {
        let step = {
            let mut guard = session.lock().unwrap_or_else(|p| p.into_inner());
            if guard.is_pending(&upload_id) {
                waited = true;
                None
            } else if let Some(outcome) = guard.finished_outcome_any(&upload_id) {
                if waited || guard.is_active() {
                    return match outcome {
                        Ok(done) => {
                            json_response(format!("{{\"sealed\":\"{}\"}}", hex_encode(&done.reply)))
                        }
                        Err(error) => error_response(error),
                    };
                }
                Some(guard.begin_finish(&upload_id))
            } else {
                Some(guard.begin_finish(&upload_id))
            }
        };
        match step {
            Some(Ok(pending)) => break pending,
            Some(Err(error)) => return error_response(error),
            None => tokio::time::sleep(DONE_POLL).await,
        }
    };
    let id = pending.upload_id;
    let size = pending.size;
    let imported = tokio::task::spawn_blocking(move || pending.import())
        .await
        .unwrap_or(Err(SnapError::Io));
    let mut guard = session.lock().unwrap_or_else(|p| p.into_inner());
    match guard.complete_finish(&id, size, imported) {
        Ok(photo) => json_response(format!("{{\"sealed\":\"{}\"}}", hex_encode(&photo.reply))),
        Err(error) => error_response(error),
    }
}
