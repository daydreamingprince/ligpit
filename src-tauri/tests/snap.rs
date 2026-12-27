//! Phone Snap: session, sealed uploads, local server and commands.
//! All data is invented and every test uses temporary folders.

use ligpit_lib::snap::protocol;
use ligpit_lib::snap::{Clock, Limits, Session, SessionOptions, SnapError};
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct FakeClock {
    now: Mutex<Instant>,
}

impl FakeClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(Instant::now()),
        })
    }

    fn advance(&self, by: Duration) {
        let mut now = self.now.lock().unwrap();
        *now += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }
}

fn fixed(byte: u8) -> [u8; 32] {
    [byte; 32]
}

fn fixed_id(byte: u8) -> [u8; 16] {
    [byte; 16]
}

fn test_session(inbox: &Path, temp: &Path, clock: Arc<FakeClock>) -> Session {
    let mut options = SessionOptions::new(inbox.to_path_buf(), temp.to_path_buf());
    options.secret = Some(fixed(0x11));
    options.server_random = Some(fixed(0x22));
    options.ttl = Duration::from_secs(600);
    options.clock = Some(clock);
    Session::with_options(options).expect("session")
}

fn pair(session: &mut Session, phone: &[u8; 32]) -> [u8; 32] {
    let server_random = session.server_random().expect("hello challenge");
    let proof = protocol::phone_proof(&fixed(0x11), &server_random, phone);
    session.verify_hello(phone, &proof).expect("pairing")
}

fn seal_meta(upload_id: &[u8; 16], name: &str, mime: &str, size: u64, pieces: u32) -> Vec<u8> {
    let meta = protocol::UploadMeta {
        name: name.to_string(),
        mime: mime.to_string(),
        size,
        pieces,
    };
    let plain = serde_json::to_vec(&meta).expect("meta json");
    protocol::seal_upload_piece(
        &fixed(0x11),
        &fixed(0x22),
        &fixed(0x33),
        upload_id,
        0,
        0,
        &plain,
    )
    .expect("seal meta")
}

#[test]
fn url_keeps_the_secret_in_the_fragment_and_debug_never_shows_it() {
    let dir = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let session = test_session(dir.path(), dir.path(), clock);
    let secret_hex = "11".repeat(32);
    let url = session.pairing_url(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)), 45678);
    assert_eq!(url, format!("http://192.168.1.20:45678/#{secret_hex}"));
    assert!(!url.split('#').next().unwrap().contains("1111"));
    let debug = format!("{session:?}");
    assert!(!debug.contains(&secret_hex));
    assert!(!debug.contains("11111111"));
    assert!(
        !debug.contains("22222222"),
        "server random stays out of Debug"
    );
}

#[test]
fn phone_proves_knowledge_and_server_proves_back_without_sending_the_secret() {
    let dir = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(dir.path(), dir.path(), clock);
    let server_random = session.server_random().unwrap();
    assert_eq!(server_random, fixed(0x22));
    let phone = fixed(0x33);
    let proof = protocol::phone_proof(&fixed(0x11), &server_random, &phone);
    assert_ne!(proof.as_slice(), &fixed(0x11));
    let server_proof = session.verify_hello(&phone, &proof).unwrap();
    assert_eq!(
        server_proof,
        protocol::server_proof(&fixed(0x11), &server_random, &phone)
    );
    assert!(session.is_paired());
    let err = session
        .verify_hello(&phone, &fixed(0x44))
        .expect_err("wrong proof");
    assert_eq!(err, SnapError::WrongProof);
    let debug = format!("{err:?} {err}");
    assert!(!debug.contains(&"11".repeat(32)));
}

#[test]
fn wrong_proofs_refuse_that_peer_and_keep_the_session_open() {
    let dir = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(dir.path(), dir.path(), clock);
    let phone = fixed(0x33);
    let _ = session.server_random().unwrap();
    for attempt in 1..=4 {
        let err = session.verify_hello(&phone, &fixed(0x44)).unwrap_err();
        assert_eq!(err, SnapError::WrongProof);
        assert!(session.is_active());
        assert_eq!(session.failed_proofs(), attempt);
    }
    let err = session.verify_hello(&phone, &fixed(0x44)).unwrap_err();
    assert_eq!(err, SnapError::TooManyAttempts);
    assert!(
        session.is_active(),
        "wrong proofs must not end the whole session"
    );
    let good = protocol::phone_proof(&fixed(0x11), &fixed(0x22), &phone);
    assert_eq!(
        session.verify_hello(&phone, &good).unwrap_err(),
        SnapError::TooManyAttempts
    );
    assert!(session.server_random().is_ok());
}

#[test]
fn only_one_phone_can_pair() {
    let dir = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(dir.path(), dir.path(), clock);
    let first = fixed(0x33);
    pair(&mut session, &first);
    let second = fixed(0x44);
    let proof = protocol::phone_proof(&fixed(0x11), &fixed(0x22), &second);
    assert_eq!(
        session.verify_hello(&second, &proof).unwrap_err(),
        SnapError::AlreadyPaired
    );
    assert_eq!(session.failed_proofs(), 0);
    // The first phone can still prove itself again.
    let again = protocol::phone_proof(&fixed(0x11), &fixed(0x22), &first);
    assert!(session.verify_hello(&first, &again).is_ok());
}

#[test]
fn expiry_arrives_after_ten_minutes_without_a_phone() {
    let dir = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(dir.path(), dir.path(), clock.clone());
    let phone = fixed(0x33);
    let _ = session.server_random().unwrap();
    clock.advance(Duration::from_secs(599));
    assert!(session.is_active());
    clock.advance(Duration::from_secs(1));
    assert!(!session.is_active());
    let proof = protocol::phone_proof(&fixed(0x11), &fixed(0x22), &phone);
    assert_eq!(
        session.verify_hello(&phone, &proof).unwrap_err(),
        SnapError::Expired
    );
    assert!(session.server_random().is_err());
}

#[test]
fn a_paired_session_also_expires_after_ten_idle_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(dir.path(), dir.path(), clock.clone());
    pair(&mut session, &fixed(0x33));
    clock.advance(Duration::from_secs(601));
    assert!(!session.is_active());
}

#[test]
fn stop_forgets_uploads_keys_and_leave_no_secret_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(&inbox, &temp, clock);
    pair(&mut session, &fixed(0x33));
    let id = fixed_id(0x55);
    let sealed = seal_meta(&id, "receipt.jpg", "image/jpeg", 3, 1);
    session.open_piece(&id, 0, &sealed).unwrap();
    assert_eq!(session.upload_count(), 1);
    session.stop();
    assert!(!session.is_active());
    assert_eq!(session.upload_count(), 0);
    assert_eq!(session.completed_bytes(), 0);
    assert!(session.server_random().is_err());
    assert!(session
        .open_piece(&id, 0, &seal_meta(&id, "a.jpg", "image/jpeg", 3, 1))
        .is_err());
    // No file anywhere under the session folders holds the secret bytes.
    for entry in walk(&inbox).into_iter().chain(walk(&temp)) {
        if let Ok(bytes) = std::fs::read(&entry) {
            assert!(!bytes.windows(32).any(|w| w == fixed(0x11)));
        }
    }
    let debug = format!("{session:?}");
    assert!(!debug.contains(&"11".repeat(32)));
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

// ---------- Receiving (B) ----------

fn jpeg_fake(width: u16, height: u16, payload: usize) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08];
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01]);
    out.extend_from_slice(b"invented-photo-");
    while out.len() < payload.max(32) {
        out.push(0x5a);
    }
    out.extend_from_slice(&[0xff, 0xd9]);
    out
}

fn png_fake(width: u32, height: u32) -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    out.extend_from_slice(&13u32.to_be_bytes());
    out.extend_from_slice(b"IHDR");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[8, 2, 0, 0, 0]);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(b"invented png");
    out
}

fn webp_fake(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(30u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8X");
    out.extend_from_slice(&10u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
    out.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
    out.extend_from_slice(b"invented webp");
    out
}

fn heic_fake(width: u32, height: u32) -> Vec<u8> {
    let mut ispe = Vec::new();
    ispe.extend_from_slice(&20u32.to_be_bytes());
    ispe.extend_from_slice(b"ispe");
    ispe.extend_from_slice(&[0, 0, 0, 0]);
    ispe.extend_from_slice(&width.to_be_bytes());
    ispe.extend_from_slice(&height.to_be_bytes());

    let mut ipco = Vec::new();
    ipco.extend_from_slice(&((8 + ispe.len()) as u32).to_be_bytes());
    ipco.extend_from_slice(b"ipco");
    ipco.extend_from_slice(&ispe);

    let mut iprp = Vec::new();
    iprp.extend_from_slice(&((8 + ipco.len()) as u32).to_be_bytes());
    iprp.extend_from_slice(b"iprp");
    iprp.extend_from_slice(&ipco);

    let mut meta = Vec::new();
    meta.extend_from_slice(&((8 + 4 + iprp.len()) as u32).to_be_bytes());
    meta.extend_from_slice(b"meta");
    meta.extend_from_slice(&[0, 0, 0, 0]);
    meta.extend_from_slice(&iprp);

    let mut ftyp = Vec::new();
    ftyp.extend_from_slice(&20u32.to_be_bytes());
    ftyp.extend_from_slice(b"ftyp");
    ftyp.extend_from_slice(b"heic");
    ftyp.extend_from_slice(&[0, 0, 0, 0]);
    ftyp.extend_from_slice(b"mif1");

    let mut out = Vec::new();
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&meta);
    out.extend_from_slice(b"invented heic");
    out
}

fn seal_data(upload_id: &[u8; 16], index: u32, pieces: u32, plain: &[u8]) -> Vec<u8> {
    protocol::seal_upload_piece(
        &fixed(0x11),
        &fixed(0x22),
        &fixed(0x33),
        upload_id,
        index,
        pieces,
        plain,
    )
    .unwrap()
}

fn start_upload(
    session: &mut Session,
    upload_id: &[u8; 16],
    name: &str,
    mime: &str,
    data: &[u8],
) -> Result<(), SnapError> {
    let meta = protocol::UploadMeta {
        name: name.to_string(),
        mime: mime.to_string(),
        size: data.len() as u64,
        pieces: protocol::pieces_for_size(data.len() as u64),
    };
    let plain = serde_json::to_vec(&meta).unwrap();
    let sealed = seal_data(upload_id, 0, 0, &plain);
    session.open_piece(upload_id, 0, &sealed).map(|_| ())
}

fn send_data_pieces(
    session: &mut Session,
    upload_id: &[u8; 16],
    data: &[u8],
) -> Result<(), SnapError> {
    let pieces = protocol::pieces_for_size(data.len() as u64);
    for index in 0..pieces {
        let start = index as usize * protocol::PIECE_PLAIN_MAX;
        let end = ((index as usize + 1) * protocol::PIECE_PLAIN_MAX).min(data.len());
        let sealed = seal_data(upload_id, index + 1, pieces, &data[start..end]);
        let reply = session.open_piece(upload_id, index + 1, &sealed)?;
        let opened = protocol::open_upload_reply(
            &fixed(0x11),
            &fixed(0x22),
            &fixed(0x33),
            upload_id,
            index + 1,
            &reply,
        )
        .unwrap();
        assert_eq!(opened, b"{\"ok\":true}");
    }
    Ok(())
}

fn upload_whole(
    session: &mut Session,
    upload_id: &[u8; 16],
    name: &str,
    mime: &str,
    data: &[u8],
) -> Result<ligpit_lib::snap::UploadedSnap, SnapError> {
    start_upload(session, upload_id, name, mime, data)?;
    send_data_pieces(session, upload_id, data)?;
    session.finish_upload(upload_id)
}

#[test]
fn a_finished_photo_arrives_in_inbox_through_intake() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Vault").join("Inbox");
    let temp = dir.path().join("snap-tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(&inbox, &temp, clock);
    pair(&mut session, &fixed(0x33));
    let data = jpeg_fake(32, 24, 400);
    let id = fixed_id(0x51);
    let photo = upload_whole(&mut session, &id, "receipt.jpg", "image/jpeg", &data).unwrap();
    assert_eq!(photo.filename, "receipt.jpg");
    assert_eq!(photo.bytes, data.len() as u64);
    assert_eq!(
        std::fs::read(inbox.join("receipt.jpg")).unwrap(),
        data,
        "Inbox holds the exact photo"
    );
    assert_eq!(
        std::fs::read_dir(&inbox).unwrap().count(),
        1,
        "no half files"
    );
    assert_eq!(
        std::fs::read_dir(&temp).unwrap().count(),
        0,
        "temp is cleaned"
    );
    let reply = protocol::open_upload_reply(
        &fixed(0x11),
        &fixed(0x22),
        &fixed(0x33),
        &id,
        protocol::DONE_REPLY_INDEX,
        &photo.reply,
    )
    .unwrap();
    let text = String::from_utf8(reply).unwrap();
    assert!(text.starts_with("{\"ok\":true,"));
    assert!(text.contains("\"name\":\"receipt.jpg\""));
    assert_eq!(session.completed_photos(), 1);
    assert_eq!(session.upload_count(), 0);
}

#[test]
fn jpg_png_heic_webp_are_checked_by_first_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(&inbox, &temp, clock);
    pair(&mut session, &fixed(0x33));
    let cases = [
        ("a.jpg", "image/jpeg", jpeg_fake(20, 20, 90), "a.jpg"),
        ("b.png", "image/png", png_fake(20, 20), "b.png"),
        ("c.heic", "image/heic", heic_fake(20, 20), "c.heic"),
        ("d.webp", "image/webp", webp_fake(20, 20), "d.webp"),
    ];
    for (i, (name, mime, data, expected)) in cases.iter().enumerate() {
        let id = fixed_id(0x60 + i as u8);
        let photo = upload_whole(&mut session, &id, name, mime, data).unwrap();
        assert_eq!(photo.filename, *expected);
        assert_eq!(std::fs::read(inbox.join(expected)).unwrap(), *data);
    }

    // A PNG claim carrying GIF bytes is refused and leaves Inbox untouched.
    let id = fixed_id(0x70);
    start_upload(
        &mut session,
        &id,
        "fake.png",
        "image/png",
        b"GIF89a-not-a-photo",
    )
    .unwrap();
    send_data_pieces(&mut session, &id, b"GIF89a-not-a-photo").unwrap();
    assert_eq!(
        session.finish_upload(&id).unwrap_err(),
        SnapError::UnsupportedType
    );
    assert!(!inbox.join("fake.png").exists());

    // Declared type and real bytes must agree.
    let id = fixed_id(0x71);
    let jpeg = jpeg_fake(20, 20, 80);
    start_upload(&mut session, &id, "mismatch.png", "image/png", &jpeg).unwrap();
    send_data_pieces(&mut session, &id, &jpeg).unwrap();
    assert_eq!(
        session.finish_upload(&id).unwrap_err(),
        SnapError::UnsupportedType
    );
    assert!(!inbox.join("mismatch.png").exists());

    // PDF is not accepted.
    let id = fixed_id(0x72);
    let pdf = b"%PDF-1.7 invented";
    assert_eq!(
        start_upload(&mut session, &id, "x.pdf", "application/pdf", pdf).unwrap_err(),
        SnapError::UnsupportedType
    );
}

#[test]
fn twenty_megabyte_and_session_limits_hold() {
    assert_eq!(protocol::MAX_PHOTO_BYTES, 20 * 1024 * 1024);
    assert_eq!(protocol::MAX_PHOTOS, 10);
    assert_eq!(protocol::MAX_SESSION_BYTES, 50 * 1024 * 1024);
    assert_eq!(protocol::MAX_FAILED_PROOFS, 5);
    assert_eq!(protocol::SESSION_TTL, Duration::from_secs(600));
    assert_eq!(
        ligpit_lib::decode::MAX_IMAGE_PIXELS,
        52_000_000,
        "same pixel ceiling as intake"
    );
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(&inbox, &temp, clock);
    pair(&mut session, &fixed(0x33));

    // Metadata claiming more than 20 MB is refused before any photo data arrives.
    let id = fixed_id(0x81);
    let too_big = protocol::UploadMeta {
        name: "huge.jpg".into(),
        mime: "image/jpeg".into(),
        size: protocol::MAX_PHOTO_BYTES + 1,
        pieces: protocol::pieces_for_size(protocol::MAX_PHOTO_BYTES + 1),
    };
    let plain = serde_json::to_vec(&too_big).unwrap();
    let sealed = seal_data(&id, 0, 0, &plain);
    assert_eq!(
        session.open_piece(&id, 0, &sealed).unwrap_err(),
        SnapError::TooLarge
    );
    assert_eq!(session.upload_count(), 0);

    // More than 52 million pixels is refused even when bytes are small.
    let huge_pixels = jpeg_fake(10_000, 6_000, 100);
    let id = fixed_id(0x82);
    start_upload(
        &mut session,
        &id,
        "hugepixels.jpg",
        "image/jpeg",
        &huge_pixels,
    )
    .unwrap();
    send_data_pieces(&mut session, &id, &huge_pixels).unwrap();
    assert_eq!(
        session.finish_upload(&id).unwrap_err(),
        SnapError::TooManyPixels
    );
    assert!(!inbox.join("hugepixels.jpg").exists());

    // Small limits exercise ten photos, the total byte cap and per-photo size.
    let mut options = SessionOptions::new(inbox.clone(), temp.clone());
    options.secret = Some(fixed(0x11));
    options.server_random = Some(fixed(0x22));
    options.clock = Some(FakeClock::new());
    options.limits = Limits {
        max_photo_bytes: 200,
        max_photos: 10,
        max_session_bytes: 1_500,
        max_failed_proofs: 5,
    };
    let mut limited = Session::with_options(options).unwrap();
    let _ = limited.server_random().unwrap();
    let proof = protocol::phone_proof(&fixed(0x11), &fixed(0x22), &fixed(0x33));
    limited.verify_hello(&fixed(0x33), &proof).unwrap();
    // A single photo over the per-photo limit is refused at metadata.
    let id = fixed_id(0x8f);
    let over = vec![0u8; 201];
    assert_eq!(
        start_upload(&mut limited, &id, "over.jpg", "image/jpeg", &over).unwrap_err(),
        SnapError::TooLarge
    );

    let mut photos = 0;
    let mut rejected = false;
    for i in 0..12u8 {
        let bytes = jpeg_fake(10, 10, 100);
        let mut padded = bytes.clone();
        padded[25] = i;
        // Keep all ten photos under the per-photo cap while pushing the session over 1500 bytes.
        let id = fixed_id(0xa0 + i);
        match upload_whole(
            &mut limited,
            &id,
            &format!("p{i}.jpg"),
            "image/jpeg",
            &padded,
        ) {
            Ok(_) => photos += 1,
            Err(err) => {
                assert!(
                    matches!(err, SnapError::TooManyPhotos | SnapError::SessionFull),
                    "unexpected {err:?}"
                );
                rejected = true;
            }
        }
    }
    assert!(rejected, "the session must stop accepting after its limits");
    assert!(photos <= 10, "at most ten photos, got {photos}");
}

#[test]
fn a_session_keeps_a_bounded_set_of_upload_ids() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let mut session = test_session(&inbox, &temp, FakeClock::new());
    pair(&mut session, &fixed(0x33));
    for i in 0..64u8 {
        let id = fixed_id(i + 1);
        session
            .open_piece(&id, 0, &seal_meta(&id, "many.jpg", "image/jpeg", 10, 1))
            .unwrap();
    }
    assert_eq!(session.upload_count(), 2);
    assert_eq!(
        session
            .open_piece(
                &fixed_id(65),
                0,
                &seal_meta(&fixed_id(65), "one-more.jpg", "image/jpeg", 10, 1)
            )
            .unwrap_err(),
        SnapError::TooManyPhotos,
        "a session stops remembering new upload ids after its cap"
    );
    assert_eq!(
        session
            .open_piece(
                &fixed_id(1),
                0,
                &seal_meta(&fixed_id(1), "again.jpg", "image/jpeg", 10, 1)
            )
            .unwrap_err(),
        SnapError::DuplicateUpload,
        "an old id is still refused after its upload was replaced"
    );
}

#[test]
fn ids_that_never_proved_the_key_do_not_count_towards_the_upload_cap() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let mut session = test_session(&inbox, &temp, FakeClock::new());
    pair(&mut session, &fixed(0x33));

    let numbered_id = |n: u32| {
        let mut id = [0u8; 16];
        id[..4].copy_from_slice(&n.to_be_bytes());
        id
    };
    let meta_plain = serde_json::to_vec(&protocol::UploadMeta {
        name: "invented.jpg".into(),
        mime: "image/jpeg".into(),
        size: 10,
        pieces: 1,
    })
    .unwrap();

    // More than sixty-four ids that never prove the one-time secret, with
    // wrong keys, a wrong phone, a changed tag, invalid metadata and a data
    // piece for an upload that was never opened.
    for n in 1..=80u32 {
        let id = numbered_id(n);
        let wrong_key = protocol::seal_upload_piece(
            &fixed(0x77),
            &fixed(0x22),
            &fixed(0x33),
            &id,
            0,
            0,
            &meta_plain,
        )
        .unwrap();
        assert_eq!(
            session.open_piece(&id, 0, &wrong_key).unwrap_err(),
            SnapError::BadPiece
        );
    }
    let wrong_phone = numbered_id(81);
    let sealed = protocol::seal_upload_piece(
        &fixed(0x11),
        &fixed(0x22),
        &fixed(0x44),
        &wrong_phone,
        0,
        0,
        &meta_plain,
    )
    .unwrap();
    assert_eq!(
        session.open_piece(&wrong_phone, 0, &sealed).unwrap_err(),
        SnapError::BadPiece
    );
    let tampered = numbered_id(82);
    let mut sealed = seal_meta(&tampered, "invented.jpg", "image/jpeg", 10, 1);
    let last = sealed.len() - 1;
    sealed[last] ^= 0x20;
    assert_eq!(
        session.open_piece(&tampered, 0, &sealed).unwrap_err(),
        SnapError::BadPiece
    );
    let empty_meta = numbered_id(83);
    let plain = serde_json::to_vec(&protocol::UploadMeta {
        name: "empty.jpg".into(),
        mime: "image/jpeg".into(),
        size: 0,
        pieces: 0,
    })
    .unwrap();
    let sealed = protocol::seal_upload_piece(
        &fixed(0x11),
        &fixed(0x22),
        &fixed(0x33),
        &empty_meta,
        0,
        0,
        &plain,
    )
    .unwrap();
    assert_eq!(
        session.open_piece(&empty_meta, 0, &sealed).unwrap_err(),
        SnapError::BadMetadata
    );
    let wrong_type = numbered_id(84);
    let plain = serde_json::to_vec(&protocol::UploadMeta {
        name: "invented.pdf".into(),
        mime: "application/pdf".into(),
        size: 10,
        pieces: 1,
    })
    .unwrap();
    let sealed = protocol::seal_upload_piece(
        &fixed(0x11),
        &fixed(0x22),
        &fixed(0x33),
        &wrong_type,
        0,
        0,
        &plain,
    )
    .unwrap();
    assert_eq!(
        session.open_piece(&wrong_type, 0, &sealed).unwrap_err(),
        SnapError::UnsupportedType
    );
    let unopened = numbered_id(85);
    let data = protocol::seal_upload_piece(
        &fixed(0x11),
        &fixed(0x22),
        &fixed(0x33),
        &unopened,
        1,
        1,
        &[0u8; 10],
    )
    .unwrap();
    assert_eq!(
        session.open_piece(&unopened, 1, &data).unwrap_err(),
        SnapError::UnknownUpload
    );
    assert_eq!(session.upload_count(), 0);

    // A rejected key holder's id can later be proved and used like any new
    // id, and all sixty-four remembered slots are still available.
    session
        .open_piece(
            &numbered_id(1),
            0,
            &seal_meta(&numbered_id(1), "used.jpg", "image/jpeg", 10, 1),
        )
        .unwrap();
    for n in 0..63u32 {
        let id = numbered_id(1000 + n);
        session
            .open_piece(&id, 0, &seal_meta(&id, "many.jpg", "image/jpeg", 10, 1))
            .unwrap();
    }
    assert_eq!(session.upload_count(), 2);
    let too_many = numbered_id(2000);
    assert_eq!(
        session
            .open_piece(
                &too_many,
                0,
                &seal_meta(&too_many, "one-more.jpg", "image/jpeg", 10, 1)
            )
            .unwrap_err(),
        SnapError::TooManyPhotos,
        "wrong-key and bad metadata ids must not spend any of the 64 slots"
    );
}

#[test]
fn changed_repeated_reordered_and_cut_uploads_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(&inbox, &temp, clock);
    pair(&mut session, &fixed(0x33));

    // Two data pieces because the photo is larger than one 256 KiB piece.
    let mut data = jpeg_fake(30, 30, 100);
    data.resize(protocol::PIECE_PLAIN_MAX + 500, 0x42);
    // Move the JPEG end marker away; dimensions are in SOF near the start.
    let id = fixed_id(0x91);
    start_upload(&mut session, &id, "big.jpg", "image/jpeg", &data).unwrap();
    let chunk1 = &data[..protocol::PIECE_PLAIN_MAX];
    let chunk2 = &data[protocol::PIECE_PLAIN_MAX..];
    let pieces = 2u32;

    // Reordered: piece 2 before piece 1.
    let p2 = seal_data(&id, 2, pieces, chunk2);
    assert_eq!(
        session.open_piece(&id, 2, &p2).unwrap_err(),
        SnapError::OutOfOrder
    );
    // Changed: one ciphertext byte flipped.
    let mut p1 = seal_data(&id, 1, pieces, chunk1);
    let last = p1.len() - 1;
    p1[last] ^= 0x01;
    assert_eq!(
        session.open_piece(&id, 1, &p1).unwrap_err(),
        SnapError::BadPiece
    );
    // Wrong total piece count in the associated data.
    let wrong_pieces =
        protocol::seal_upload_piece(&fixed(0x11), &fixed(0x22), &fixed(0x33), &id, 1, 1, chunk1)
            .unwrap();
    assert_eq!(
        session.open_piece(&id, 1, &wrong_pieces).unwrap_err(),
        SnapError::BadPiece
    );

    // Valid piece 1, repeated piece 1, changed piece 2, then cut before done.
    let p1 = seal_data(&id, 1, pieces, chunk1);
    session.open_piece(&id, 1, &p1).unwrap();
    assert_eq!(
        session.open_piece(&id, 1, &p1).unwrap_err(),
        SnapError::DuplicatePiece
    );
    assert_eq!(
        session.finish_upload(&id).unwrap_err(),
        SnapError::Incomplete
    );
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
    let mut p2 = seal_data(&id, 2, pieces, chunk2);
    let flip = p2.len() / 2;
    p2[flip] ^= 0x80;
    assert_eq!(
        session.open_piece(&id, 2, &p2).unwrap_err(),
        SnapError::BadPiece
    );
    assert_eq!(
        session.finish_upload(&id).unwrap_err(),
        SnapError::Incomplete
    );
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);

    // Metadata that lies about the piece count is refused.
    let id = fixed_id(0x92);
    let meta = protocol::UploadMeta {
        name: "liar.jpg".into(),
        mime: "image/jpeg".into(),
        size: 10,
        pieces: 3,
    };
    let plain = serde_json::to_vec(&meta).unwrap();
    let sealed = seal_data(&id, 0, 0, &plain);
    assert_eq!(
        session.open_piece(&id, 0, &sealed).unwrap_err(),
        SnapError::BadMetadata
    );

    // A changed metadata box is refused too.
    let id = fixed_id(0x93);
    let mut meta_sealed = seal_meta(&id, "x.jpg", "image/jpeg", 10, 1);
    let last = meta_sealed.len() - 1;
    meta_sealed[last] ^= 0x40;
    assert_eq!(
        session.open_piece(&id, 0, &meta_sealed).unwrap_err(),
        SnapError::BadPiece
    );
}

#[test]
fn a_second_phone_can_neither_pair_nor_upload() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(&inbox, &temp, clock);
    let phone_one = fixed(0x33);
    let phone_two = fixed(0x44);

    // Unpaired uploads are refused.
    let id = fixed_id(0x95);
    let data = jpeg_fake(16, 16, 70);
    assert_eq!(
        start_upload(&mut session, &id, "a.jpg", "image/jpeg", &data).unwrap_err(),
        SnapError::Unauthorized
    );

    pair(&mut session, &phone_one);
    let proof_two = protocol::phone_proof(&fixed(0x11), &fixed(0x22), &phone_two);
    assert_eq!(
        session.verify_hello(&phone_two, &proof_two).unwrap_err(),
        SnapError::AlreadyPaired
    );

    // Pieces sealed by the second phone's keys cannot be opened.
    let meta = protocol::UploadMeta {
        name: "evil.jpg".into(),
        mime: "image/jpeg".into(),
        size: data.len() as u64,
        pieces: 1,
    };
    let plain = serde_json::to_vec(&meta).unwrap();
    let sealed =
        protocol::seal_upload_piece(&fixed(0x11), &fixed(0x22), &phone_two, &id, 0, 0, &plain)
            .unwrap();
    assert_eq!(
        session.open_piece(&id, 0, &sealed).unwrap_err(),
        SnapError::BadPiece
    );
    assert_eq!(session.upload_count(), 0);

    // The first phone still works.
    let photo = upload_whole(&mut session, &id, "good.jpg", "image/jpeg", &data).unwrap();
    assert_eq!(photo.filename, "good.jpg");
}

#[test]
fn heic_box_size_wraparound_is_refused() {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&20u32.to_be_bytes());
    bytes.extend_from_slice(b"ftypheic");
    bytes.extend_from_slice(&[0u8; 4]);
    bytes.extend_from_slice(b"mif1");
    bytes.extend_from_slice(&1u32.to_be_bytes());
    bytes.extend_from_slice(b"free");
    bytes.extend_from_slice(&0u64.wrapping_sub(20).to_be_bytes());
    assert_eq!(bytes.len(), 36);
    assert_eq!(
        ligpit_lib::snap::image::inspect_image(&bytes).unwrap_err(),
        SnapError::UnsupportedType
    );
}

#[test]
fn same_name_gets_a_numbered_copy_and_bad_names_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(&inbox, &temp, clock);
    pair(&mut session, &fixed(0x33));
    let first = jpeg_fake(20, 20, 90);
    let mut second = first.clone();
    second[10] ^= 0x0f;
    let a = upload_whole(
        &mut session,
        &fixed_id(0xb1),
        "receipt.jpg",
        "image/jpeg",
        &first,
    )
    .unwrap();
    let b = upload_whole(
        &mut session,
        &fixed_id(0xb2),
        "receipt.jpg",
        "image/jpeg",
        &second,
    )
    .unwrap();
    assert_eq!(a.filename, "receipt.jpg");
    assert_eq!(b.filename, "receipt (2).jpg");
    assert_eq!(
        std::fs::read(inbox.join("receipt (2).jpg")).unwrap(),
        second
    );

    // A name with a different case/extension still lands with the real type's extension.
    let c = upload_whole(
        &mut session,
        &fixed_id(0xb3),
        "  Invented  Photo.JPG ",
        "image/jpeg",
        &first,
    )
    .unwrap();
    assert_eq!(c.filename, "Invented Photo.jpg");

    for (i, bad) in ["../x.jpg", "a/b.jpg", "..", "", "a\\b.jpg"]
        .iter()
        .enumerate()
    {
        let id = fixed_id(0xc0 + i as u8);
        let meta = protocol::UploadMeta {
            name: (*bad).to_string(),
            mime: "image/jpeg".into(),
            size: 10,
            pieces: 1,
        };
        let plain = serde_json::to_vec(&meta).unwrap();
        let sealed = seal_data(&id, 0, 0, &plain);
        assert_eq!(
            session.open_piece(&id, 0, &sealed).unwrap_err(),
            SnapError::BadMetadata,
            "name {bad:?}"
        );
    }
}

#[test]
fn empty_photo_metadata_is_bad_metadata_not_too_large() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let mut session = test_session(&inbox, &temp, FakeClock::new());
    pair(&mut session, &fixed(0x33));
    for (i, pieces) in [0u32, 1u32].into_iter().enumerate() {
        let id = fixed_id(0xe0 + i as u8);
        let meta = protocol::UploadMeta {
            name: "empty.jpg".into(),
            mime: "image/jpeg".into(),
            size: 0,
            pieces,
        };
        let plain = serde_json::to_vec(&meta).unwrap();
        let sealed = seal_data(&id, 0, 0, &plain);
        assert_eq!(
            session.open_piece(&id, 0, &sealed).unwrap_err(),
            SnapError::BadMetadata,
            "pieces {pieces}"
        );
        assert_eq!(
            session.report().refused,
            None,
            "empty metadata shows no size refusal"
        );
    }
    assert_eq!(session.upload_count(), 0);
}

#[test]
fn stop_in_the_middle_of_a_photo_refuses_the_rest_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(&inbox, &temp, clock);
    pair(&mut session, &fixed(0x33));
    let mut data = jpeg_fake(30, 30, 100);
    data.resize(protocol::PIECE_PLAIN_MAX + 200, 0x24);
    let id = fixed_id(0xd1);
    start_upload(&mut session, &id, "half.jpg", "image/jpeg", &data).unwrap();
    let sealed = seal_data(&id, 1, 2, &data[..protocol::PIECE_PLAIN_MAX]);
    session.open_piece(&id, 1, &sealed).unwrap();
    session.stop();
    let sealed2 = seal_data(&id, 2, 2, &data[protocol::PIECE_PLAIN_MAX..]);
    assert_eq!(
        session.open_piece(&id, 2, &sealed2).unwrap_err(),
        SnapError::Stopped
    );
    assert_eq!(session.finish_upload(&id).unwrap_err(), SnapError::Stopped);
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(&temp).unwrap().count(), 0);
}

// ---------- Server (C) ----------

use ligpit_lib::snap::addresses::{choose_address, AddressFinder};
use ligpit_lib::snap::server::{bind, is_private_bind_address, ServerConfig, CSP};
use std::collections::HashMap;
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

struct FakeFinder(Vec<Ipv4Addr>);
impl AddressFinder for FakeFinder {
    fn lan_ipv4(&self) -> Vec<Ipv4Addr> {
        self.0.clone()
    }
}

fn session_arc(inbox: &Path, temp: &Path, clock: Arc<FakeClock>) -> Arc<Mutex<Session>> {
    Arc::new(Mutex::new(test_session(inbox, temp, clock)))
}

fn request_bytes(
    method: &str,
    path: &str,
    host: &str,
    body: Option<&[u8]>,
    origin: Option<&str>,
) -> Vec<u8> {
    let mut out = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n");
    if let Some(origin) = origin {
        out.push_str(&format!("Origin: {origin}\r\n"));
    }
    if let Some(body) = body {
        out.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    out.push_str("Connection: close\r\n\r\n");
    let mut bytes = out.into_bytes();
    if let Some(body) = body {
        bytes.extend_from_slice(body);
    }
    bytes
}

async fn send_raw(addr: SocketAddr, raw: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(raw).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut out)).await;
    out
}

fn parse_response(raw: &[u8]) -> (u16, HashMap<String, String>, Vec<u8>) {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("response head");
    let head = std::str::from_utf8(&raw[..split]).expect("utf8 head");
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap();
    let status: u16 = status_line.split(' ').nth(1).unwrap().parse().unwrap();
    let mut headers = HashMap::new();
    for line in lines {
        let (name, value) = line.split_once(':').unwrap();
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    (status, headers, raw[split + 4..].to_vec())
}

fn assert_safe_headers(headers: &HashMap<String, String>, expect_csp: bool) {
    assert!(!headers.contains_key("server"), "no Server header");
    assert!(
        !headers.keys().any(|k| k.starts_with("access-control-")),
        "no CORS headers"
    );
    assert_eq!(
        headers.get("cache-control").map(String::as_str),
        Some("no-store")
    );
    if expect_csp {
        assert_eq!(
            headers.get("content-security-policy").map(String::as_str),
            Some(CSP)
        );
    }
}

#[test]
fn server_binds_only_a_chosen_private_address_and_finds_it_via_a_stand_in() {
    assert!(!is_private_bind_address(Ipv4Addr::UNSPECIFIED));
    assert!(!is_private_bind_address(Ipv4Addr::new(255, 255, 255, 255)));
    assert!(!is_private_bind_address(Ipv4Addr::new(224, 0, 0, 1)));
    assert!(!is_private_bind_address(Ipv4Addr::new(8, 8, 8, 8)));
    assert!(!is_private_bind_address(Ipv4Addr::new(172, 32, 0, 1)));
    assert!(is_private_bind_address(Ipv4Addr::new(127, 0, 0, 1)));
    assert!(is_private_bind_address(Ipv4Addr::new(192, 168, 1, 5)));
    assert!(is_private_bind_address(Ipv4Addr::new(10, 0, 0, 7)));
    assert!(is_private_bind_address(Ipv4Addr::new(172, 16, 4, 4)));
    assert!(is_private_bind_address(Ipv4Addr::new(169, 254, 1, 1)));
    assert!(is_private_bind_address(Ipv4Addr::new(100, 64, 1, 1)));
    assert_eq!(
        choose_address(&FakeFinder(vec![
            Ipv4Addr::new(100, 64, 1, 1),
            Ipv4Addr::new(192, 168, 1, 20),
        ])),
        Some(Ipv4Addr::new(192, 168, 1, 20)),
        "carrier NAT and VPN ranges are not picked automatically"
    );
    assert_eq!(
        choose_address(&FakeFinder(vec![
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::new(8, 8, 8, 8),
            Ipv4Addr::new(192, 168, 1, 20),
        ])),
        Some(Ipv4Addr::new(192, 168, 1, 20))
    );
    assert_eq!(choose_address(&FakeFinder(vec![])), None);

    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let session = session_arc(dir.path(), dir.path(), FakeClock::new());
        let config = ServerConfig::default();
        let err = bind(session.clone(), Ipv4Addr::UNSPECIFIED, config)
            .await
            .unwrap_err();
        assert_eq!(err, ligpit_lib::snap::server::ServerError::BadAddress);
        assert!(bind(session.clone(), Ipv4Addr::new(8, 8, 8, 8), config)
            .await
            .is_err());
        let server = bind(session.clone(), Ipv4Addr::new(127, 0, 0, 1), config)
            .await
            .unwrap();
        assert_eq!(
            server.address.ip(),
            std::net::IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))
        );
        assert_ne!(server.port(), 0);
        let response = send_raw(
            server.address,
            &request_bytes("GET", "/", &server.address.to_string(), None, None),
        )
        .await;
        let (status, _, _) = parse_response(&response);
        assert_eq!(status, 200);
        server.shutdown().await;
    });
}

#[test]
fn only_the_six_routes_answer_with_strict_headers() {
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let session = session_arc(&inbox, &temp, FakeClock::new());
        let config = ServerConfig::default();
        let server = bind(session.clone(), Ipv4Addr::new(127, 0, 0, 1), config)
            .await
            .unwrap();
        let addr = server.address;
        let host = addr.to_string();
        let secret_hex = "11".repeat(32);

        for (path, content_type, marker) in [
            ("/", "text/html", "Add to Ligpit"),
            ("/app.js", "text/javascript", "window.ligpitSend"),
            ("/app.css", "text/css", "data-state"),
        ] {
            let raw = send_raw(addr, &request_bytes("GET", path, &host, None, None)).await;
            let (status, headers, body) = parse_response(&raw);
            assert_eq!(status, 200, "{path}");
            assert_safe_headers(&headers, true);
            assert!(headers["content-type"].contains(content_type));
            let text = String::from_utf8(body).unwrap();
            assert!(text.contains(marker), "{path}");
            assert!(!text.contains("http://") && !text.contains("https://"));
            assert!(!text
                .replace("<script src=\"/app.js\" defer></script>", "")
                .contains("<script"));
            assert!(!text.contains("style="));
            assert!(!text.contains("getUserMedia"));
            assert!(!text.contains(&secret_hex));
        }

        let raw = send_raw(addr, &request_bytes("GET", "/api/hello", &host, None, None)).await;
        let (status, headers, body) = parse_response(&raw);
        assert_eq!(status, 200);
        assert_safe_headers(&headers, true);
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["s"], "22".repeat(32));
        assert!(!String::from_utf8(body).unwrap().contains(&secret_hex));

        for (method, path) in [
            ("GET", "/api/pair"),
            ("POST", "/api/upload"),
            ("GET", "/api/piece"),
            ("GET", "/Inbox/"),
            ("GET", "/../etc/passwd"),
            ("GET", "/.ligpit/metadata"),
            ("GET", "/index.html"),
            ("GET", "/api/hello/"),
            ("OPTIONS", "/"),
            ("HEAD", "/"),
            ("POST", "/app.js"),
            ("GET", "/api/done"),
        ] {
            let body = if method == "POST" {
                Some(b"{}".as_slice())
            } else {
                None
            };
            let raw = send_raw(addr, &request_bytes(method, path, &host, body, None)).await;
            let (status, headers, _) = parse_response(&raw);
            assert_eq!(status, 404, "{method} {path}");
            assert_safe_headers(&headers, true);
        }

        // DNS rebinding: a different Host is refused.
        let raw = send_raw(
            addr,
            &request_bytes("GET", "/", "evil.example:80", None, None),
        )
        .await;
        let (status, headers, body) = parse_response(&raw);
        assert_eq!(status, 400);
        assert_safe_headers(&headers, true);
        assert!(!String::from_utf8_lossy(&body).contains(&secret_hex));
        // Missing Host is refused too.
        let raw = b"GET / HTTP/1.1\r\nConnection: close\r\n\r\n";
        let (status, _, _) = parse_response(&send_raw(addr, raw).await);
        assert_eq!(status, 400);

        // Origin must match exactly when present.
        for origin in ["http://evil.example", "null", "https://127.0.0.1"] {
            let raw = send_raw(addr, &request_bytes("GET", "/", &host, None, Some(origin))).await;
            let (status, _, _) = parse_response(&raw);
            assert_eq!(status, 403, "origin {origin}");
        }
        let raw = send_raw(
            addr,
            &request_bytes("GET", "/", &host, None, Some(&format!("http://{host}"))),
        )
        .await;
        assert_eq!(parse_response(&raw).0, 200);

        server.shutdown().await;
    });
}

#[test]
fn sealed_upload_over_http_and_cut_uploads_are_refused() {
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let session = session_arc(&inbox, &temp, FakeClock::new());
        let server = bind(
            session.clone(),
            Ipv4Addr::new(127, 0, 0, 1),
            ServerConfig::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        let host = addr.to_string();
        let origin = format!("http://{host}");

        let (status, _, body) = parse_response(
            &send_raw(addr, &request_bytes("GET", "/api/hello", &host, None, None)).await,
        );
        assert_eq!(status, 200);
        let hello: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let s_hex = hello["s"].as_str().unwrap().to_string();
        assert_eq!(s_hex, "22".repeat(32));

        // One wrong proof is refused and counted, then the real phone pairs.
        let phone = fixed(0x33);
        let mut wrong = protocol::phone_proof(&fixed(0x11), &fixed(0x22), &phone);
        wrong[0] ^= 1;
        let wrong_body = serde_json::to_vec(&serde_json::json!({
            "c": "33".repeat(32),
            "proof": ligpit_lib::snap::crypto::hex_encode(&wrong),
        }))
        .unwrap();
        let (status, _, body) = parse_response(
            &send_raw(
                addr,
                &request_bytes(
                    "POST",
                    "/api/hello",
                    &host,
                    Some(&wrong_body),
                    Some(&origin),
                ),
            )
            .await,
        );
        assert_eq!(status, 403);
        assert!(!String::from_utf8_lossy(&body).contains(&"11".repeat(32)));

        let proof = protocol::phone_proof(&fixed(0x11), &fixed(0x22), &phone);
        let good_body = serde_json::to_vec(&serde_json::json!({
            "c": "33".repeat(32),
            "proof": ligpit_lib::snap::crypto::hex_encode(&proof),
        }))
        .unwrap();
        let (status, _, body) = parse_response(
            &send_raw(
                addr,
                &request_bytes("POST", "/api/hello", &host, Some(&good_body), Some(&origin)),
            )
            .await,
        );
        assert_eq!(status, 200);
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            reply["proof"],
            ligpit_lib::snap::crypto::hex_encode(&protocol::server_proof(
                &fixed(0x11),
                &fixed(0x22),
                &phone
            ))
        );

        let data = jpeg_fake(40, 30, 500);
        let id = fixed_id(0xe1);
        let meta = protocol::UploadMeta {
            name: "receipt.jpg".into(),
            mime: "image/jpeg".into(),
            size: data.len() as u64,
            pieces: 1,
        };
        let meta_plain = serde_json::to_vec(&meta).unwrap();
        let sealed_meta = seal_data(&id, 0, 0, &meta_plain);
        let piece_body = serde_json::to_vec(&serde_json::json!({
            "upload": "e1".repeat(16),
            "index": 0,
            "data": ligpit_lib::snap::crypto::hex_encode(&sealed_meta),
        }))
        .unwrap();
        let (status, _, body) = parse_response(
            &send_raw(
                addr,
                &request_bytes(
                    "POST",
                    "/api/piece",
                    &host,
                    Some(&piece_body),
                    Some(&origin),
                ),
            )
            .await,
        );
        assert_eq!(status, 200);
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let sealed_reply =
            ligpit_lib::snap::crypto::hex_decode(reply["sealed"].as_str().unwrap()).unwrap();
        let opened =
            protocol::open_upload_reply(&fixed(0x11), &fixed(0x22), &phone, &id, 0, &sealed_reply)
                .unwrap();
        assert_eq!(opened, b"{\"ok\":true}");

        // Cut upload: done before the data piece is refused and Inbox stays empty.
        let done_body =
            serde_json::to_vec(&serde_json::json!({"upload": "e1".repeat(16)})).unwrap();
        let (status, _, _) = parse_response(
            &send_raw(
                addr,
                &request_bytes("POST", "/api/done", &host, Some(&done_body), Some(&origin)),
            )
            .await,
        );
        assert_eq!(status, 400);
        assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 0);

        let sealed_data = seal_data(&id, 1, 1, &data);
        let data_body = serde_json::to_vec(&serde_json::json!({
            "upload": "e1".repeat(16),
            "index": 1,
            "data": ligpit_lib::snap::crypto::hex_encode(&sealed_data),
        }))
        .unwrap();
        let (status, _, _) = parse_response(
            &send_raw(
                addr,
                &request_bytes("POST", "/api/piece", &host, Some(&data_body), Some(&origin)),
            )
            .await,
        );
        assert_eq!(status, 200);
        let (status, _, body) = parse_response(
            &send_raw(
                addr,
                &request_bytes("POST", "/api/done", &host, Some(&done_body), Some(&origin)),
            )
            .await,
        );
        assert_eq!(status, 200);
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let sealed_reply =
            ligpit_lib::snap::crypto::hex_decode(reply["sealed"].as_str().unwrap()).unwrap();
        let opened = protocol::open_upload_reply(
            &fixed(0x11),
            &fixed(0x22),
            &phone,
            &id,
            protocol::DONE_REPLY_INDEX,
            &sealed_reply,
        )
        .unwrap();
        let text = String::from_utf8(opened).unwrap();
        assert!(text.contains("\"name\":\"receipt.jpg\""));
        assert_eq!(std::fs::read(inbox.join("receipt.jpg")).unwrap(), data);

        // A declared body bigger than one piece is refused before reading it.
        let mut big_head =
            format!("POST /api/piece HTTP/1.1\r\nHost: {host}\r\nContent-Length: 20000000\r\n\r\n")
                .into_bytes();
        assert!(big_head.starts_with(b"POST"));
        let raw = send_raw(addr, &big_head).await;
        let (status, headers, _) = parse_response(&raw);
        assert_eq!(status, 413);
        assert_safe_headers(&headers, true);
        big_head.clear();

        server.shutdown().await;
    });
}

#[test]
fn slow_senders_are_dropped_and_connections_are_capped() {
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let session = session_arc(&inbox, &temp, FakeClock::new());
        let config = ServerConfig {
            header_timeout: Duration::from_millis(150),
            body_timeout: Duration::from_millis(250),
            write_timeout: Duration::from_millis(500),
            max_connections: 2,
        };
        let server = bind(session.clone(), Ipv4Addr::new(127, 0, 0, 1), config)
            .await
            .unwrap();
        let addr = server.address;
        let host = addr.to_string();

        // Silent sender: sends nothing, server closes the connection.
        let mut silent = TcpStream::connect(addr).await.unwrap();
        let mut buf = [0u8; 16];
        let read = tokio::time::timeout(Duration::from_secs(2), silent.read(&mut buf))
            .await
            .expect("silent sender must be dropped in time");
        assert!(
            matches!(read, Ok(0) | Err(_)),
            "silent sender closed: {read:?}"
        );

        // A header that never ends is dropped.
        let mut endless = TcpStream::connect(addr).await.unwrap();
        endless
            .write_all(format!("GET / HTTP/1.1\r\nHost: {host}\r\nX: ").as_bytes())
            .await
            .unwrap();
        let pump = tokio::spawn(async move {
            let chunk = vec![b'a'; 256];
            for _ in 0..2000 {
                if endless.write_all(&chunk).await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        });
        // The server must still answer a normal request while that one is cut.
        tokio::time::sleep(Duration::from_millis(300)).await;
        pump.abort();
        let raw = send_raw(addr, &request_bytes("GET", "/", &host, None, None)).await;
        assert_eq!(parse_response(&raw).0, 200);

        // Slow body: headers arrive, then one byte and silence.
        let mut slow = TcpStream::connect(addr).await.unwrap();
        slow.write_all(
            format!(
                "POST /api/piece HTTP/1.1\r\nHost: {host}\r\nContent-Length: 100\r\n\r\n{{\"x\":"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut slow_buf = [0u8; 64];
        let read = tokio::time::timeout(Duration::from_secs(2), slow.read(&mut slow_buf))
            .await
            .expect("slow body dropped");
        assert!(matches!(read, Ok(0) | Err(_)));
        let raw = send_raw(addr, &request_bytes("GET", "/", &host, None, None)).await;
        assert_eq!(parse_response(&raw).0, 200);

        // Two silent connections fill the cap; the third is dropped at once.
        let _c1 = TcpStream::connect(addr).await.unwrap();
        let _c2 = TcpStream::connect(addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        let mut third = TcpStream::connect(addr).await.unwrap();
        let _ = third
            .write_all(&request_bytes("GET", "/", &host, None, None))
            .await;
        let mut third_buf = [0u8; 32];
        let read =
            tokio::time::timeout(Duration::from_millis(120), third.read(&mut third_buf)).await;
        match read {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => {}
            other => panic!("third connection should be dropped, got {other:?}"),
        }
        // After the silent ones time out, the server serves again.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let raw = send_raw(addr, &request_bytes("GET", "/", &host, None, None)).await;
        assert_eq!(parse_response(&raw).0, 200);

        server.shutdown().await;
    });
}

#[test]
fn a_thousand_random_bodies_never_break_the_server() {
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let session = session_arc(&inbox, &temp, FakeClock::new());
        let server = bind(
            session.clone(),
            Ipv4Addr::new(127, 0, 0, 1),
            ServerConfig::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        let host = addr.to_string();

        let mut state = 0x1234_5678_9abc_def0u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let paths = ["/api/piece", "/api/done", "/api/hello", "/", "/nope"];
        for i in 0..1000usize {
            let len = (next() % 400) as usize;
            let mut body = vec![0u8; len];
            for byte in body.iter_mut() {
                *byte = (next() & 0xff) as u8;
            }
            if i % 7 == 0 {
                // Raw garbage header/body mix.
                let mut raw = body.clone();
                raw.extend_from_slice(b"\r\n\r\n");
                let mut stream = TcpStream::connect(addr).await.unwrap();
                let _ = stream.write_all(&raw).await;
                let mut out = Vec::new();
                let _ = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut out))
                    .await;
            } else {
                let path = paths[(next() as usize) % paths.len()];
                let method = if i % 3 == 0 { "GET" } else { "POST" };
                let body_opt = if method == "POST" {
                    Some(body.as_slice())
                } else {
                    None
                };
                let raw = request_bytes(method, path, &host, body_opt, None);
                let mut stream = TcpStream::connect(addr).await.unwrap();
                stream.write_all(&raw).await.unwrap();
                let mut out = Vec::new();
                let read =
                    tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut out))
                        .await;
                assert!(read.is_ok(), "request {i} hung");
                if !out.is_empty() {
                    let (status, _, _) = parse_response(&out);
                    assert!((200..500).contains(&status), "request {i} status {status}");
                }
            }
        }
        let raw = send_raw(addr, &request_bytes("GET", "/", &host, None, None)).await;
        assert_eq!(parse_response(&raw).0, 200);
        server.shutdown().await;
    });
}

#[test]
fn the_listener_cannot_outlive_stop_drop_expiry_or_shutdown() {
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();

        // Stop ends the listener.
        let session = session_arc(&inbox, &temp, FakeClock::new());
        let server = bind(
            session.clone(),
            Ipv4Addr::new(127, 0, 0, 1),
            ServerConfig::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        session.lock().unwrap().stop();
        let start = Instant::now();
        while !server.is_stopped() && start.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(server.is_stopped(), "stop closes listener");
        assert!(TcpStream::connect(addr).await.is_err());

        // Dropping the session (vault switched or app closed) closes it too.
        let session = session_arc(&inbox, &temp, FakeClock::new());
        let server = bind(
            session.clone(),
            Ipv4Addr::new(127, 0, 0, 1),
            ServerConfig::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        drop(session);
        let start = Instant::now();
        while !server.is_stopped() && start.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(server.is_stopped(), "dropped session closes listener");
        assert!(TcpStream::connect(addr).await.is_err());

        // Expiry closes it too.
        let clock = FakeClock::new();
        let session = session_arc(&inbox, &temp, clock.clone());
        let server = bind(
            session.clone(),
            Ipv4Addr::new(127, 0, 0, 1),
            ServerConfig::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        clock.advance(Duration::from_secs(601));
        let start = Instant::now();
        while !server.is_stopped() && start.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(server.is_stopped(), "expired session closes listener");
        assert!(TcpStream::connect(addr).await.is_err());

        // Explicit shutdown closes it at once.
        let session = session_arc(&inbox, &temp, FakeClock::new());
        let server = bind(
            session.clone(),
            Ipv4Addr::new(127, 0, 0, 1),
            ServerConfig::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        server.shutdown().await;
        assert!(TcpStream::connect(addr).await.is_err());
    });
}

// ---------- Worked example ----------

fn range(start: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| start.wrapping_add(i as u8)).collect()
}

fn array32(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(bytes);
    out
}

#[test]
fn worked_example_matches_the_protocol_document() {
    let secret = array32(&range(0x00, 32));
    let server_random = array32(&range(0x20, 32));
    let phone = array32(&range(0x40, 32));
    let upload_id: [u8; 16] = range(0x60, 16).try_into().unwrap();
    let h = |s: &str| s.to_string();
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&secret),
        h("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f")
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&server_random),
        h("202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f")
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&phone),
        h("404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f")
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&upload_id),
        h("606162636465666768696a6b6c6d6e6f")
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&protocol::phone_proof_key(
            &secret,
            &server_random,
            &phone
        )),
        h("77ee86a34cd6c0b5928126615fb15323ab105c6ee6e66f4cf3e906b0ad4d9def")
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&protocol::server_proof_key(
            &secret,
            &server_random,
            &phone
        )),
        h("128e43102dc71ee2c5b37bb270003dd3a33784817f2c0b72995d461759abfd32")
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&protocol::phone_proof(
            &secret,
            &server_random,
            &phone
        )),
        h("6b037d91dda3c115639f85640c6d8194fbb35038c530ae495fdf84804acc5cae")
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&protocol::server_proof(
            &secret,
            &server_random,
            &phone
        )),
        h("f04513fc3ecb770eb967475455fd0c1cc2a6d2af217344faff273c41053d50b4")
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&protocol::upload_request_key(
            &secret,
            &server_random,
            &phone,
            &upload_id
        )),
        h("a3bd0c0ea1135067767167864d8754a86661f0ad64261c6019f1b12a488b653f")
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&protocol::upload_reply_key(
            &secret,
            &server_random,
            &phone,
            &upload_id
        )),
        h("1355506999a359b4eb43ab9f45cf15b31dbe40f049b2f404e0309dc62ab919b2")
    );
    let meta_plain = br#"{"name":"receipt.jpg","type":"image/jpeg","size":3,"pieces":1}"#;
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&protocol::piece_aad(&upload_id, 0, 0)),
        h("6c69677069742d736e61702d7631207069656365606162636465666768696a6b6c6d6e6f0000000000000000")
    );
    let meta_sealed = protocol::seal_upload_piece(
        &secret,
        &server_random,
        &phone,
        &upload_id,
        0,
        0,
        meta_plain,
    )
    .unwrap();
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&meta_sealed),
        h("378990a48109a4ab0b2cb0d0b6fd97b5b580fb0f98585982a884903bab37b47760ec85551bd6a17a260b09220830156a1e8d86d8deb7380418923f4f7ba106898ec0a74934898a44008a3208aaa2")
    );
    assert_eq!(
        protocol::open_upload_piece(
            &secret,
            &server_random,
            &phone,
            &upload_id,
            0,
            0,
            &meta_sealed
        )
        .unwrap(),
        meta_plain
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&protocol::piece_aad(&upload_id, 1, 1)),
        h("6c69677069742d736e61702d7631207069656365606162636465666768696a6b6c6d6e6f0000000100000001")
    );
    let data_sealed =
        protocol::seal_upload_piece(&secret, &server_random, &phone, &upload_id, 1, 1, b"abc")
            .unwrap();
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&data_sealed),
        h("47b8e87ae87833a9823497e74bbd700d1af08f")
    );
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&protocol::reply_aad(&upload_id, 0)),
        h("6c69677069742d736e61702d7631207265706c79606162636465666768696a6b6c6d6e6f0000000000000000")
    );
    let reply = protocol::seal_upload_reply(
        &secret,
        &server_random,
        &phone,
        &upload_id,
        0,
        b"{\"ok\":true}",
    )
    .unwrap();
    assert_eq!(
        ligpit_lib::snap::crypto::hex_encode(&reply),
        h("017a69ee14529ba6c1b7ea9a1de8d5501473a64ff5d1a7f3593197")
    );
    assert_eq!(
        protocol::open_upload_reply(&secret, &server_random, &phone, &upload_id, 0, &reply)
            .unwrap(),
        b"{\"ok\":true}"
    );
}

// ---------- Commands (D) ----------

use image::DynamicImage;
use ligpit_lib::commands::{AppState, VaultState};
use ligpit_lib::intake::ImportStatus;
use ligpit_lib::ocr::{OcrEngine, OcrOutput};
use ligpit_lib::snap::{PhotoImporter, UploadedSnap};
use std::sync::Weak;

struct QuietEngine;

impl OcrEngine for QuietEngine {
    fn ocr_image(&self, _image: &DynamicImage) -> ligpit_lib::ocr::Result<OcrOutput> {
        Ok(OcrOutput {
            text: String::new(),
            lines: Vec::new(),
            engine: "snap-test".to_string(),
            duration_ms: 0,
        })
    }
}

struct StateImporter {
    state: Weak<AppState>,
    seen: Mutex<Vec<ligpit_lib::intake::ImportedFile>>,
}

impl PhotoImporter for StateImporter {
    fn import(&self, source: &Path) -> Result<UploadedSnap, SnapError> {
        let state = self.state.upgrade().ok_or(SnapError::ImportFailed)?;
        let mut results = state
            .import_paths(vec![source.to_path_buf()])
            .map_err(|_| SnapError::ImportFailed)?;
        let result = results.pop().ok_or(SnapError::ImportFailed)?;
        let uploaded = if result.status == ImportStatus::NotAdded {
            Err(SnapError::ImportFailed)
        } else {
            let filename = result
                .path
                .as_deref()
                .and_then(|path| Path::new(path).file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| result.source_name.clone());
            Ok(UploadedSnap {
                filename,
                bytes: result.bytes.unwrap_or(0),
                reply: Vec::new(),
            })
        };
        self.seen.lock().unwrap().push(result);
        uploaded
    }
}

type ImportSignal = Arc<(Mutex<bool>, Condvar)>;

struct GatedImporter {
    inner: Arc<dyn PhotoImporter>,
    started: ImportSignal,
    release: ImportSignal,
}

impl PhotoImporter for GatedImporter {
    fn import(&self, source: &Path) -> Result<UploadedSnap, SnapError> {
        {
            let (lock, cvar) = &*self.started;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        {
            let (lock, cvar) = &*self.release;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = cvar.wait(released).unwrap();
            }
        }
        self.inner.import(source)
    }
}

struct ReleaseOnDrop(ImportSignal);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.0;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
}

fn http_done_request(addr: SocketAddr, upload_id: &[u8; 16]) -> Vec<u8> {
    let host = addr.to_string();
    let origin = format!("http://{host}");
    let body = serde_json::to_vec(
        &serde_json::json!({"upload": ligpit_lib::snap::crypto::hex_encode(upload_id)}),
    )
    .unwrap();
    request_bytes("POST", "/api/done", &host, Some(&body), Some(&origin))
}

async fn http_upload_pieces(
    addr: SocketAddr,
    secret: &[u8; 32],
    upload_id: &[u8; 16],
    name: &str,
    data: &[u8],
) -> Result<[u8; 32], (u16, String)> {
    let host = addr.to_string();
    let origin = format!("http://{host}");
    let raw = send_raw(addr, &request_bytes("GET", "/api/hello", &host, None, None)).await;
    let (status, _, body) = parse_response(&raw);
    assert_eq!(status, 200);
    let hello: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let s_bytes = ligpit_lib::snap::crypto::hex_decode(hello["s"].as_str().unwrap()).unwrap();
    let server_random = array32(&s_bytes);
    let phone = fixed(0x33);
    let proof = protocol::phone_proof(secret, &server_random, &phone);
    let body = serde_json::to_vec(&serde_json::json!({
        "c": ligpit_lib::snap::crypto::hex_encode(&phone),
        "proof": ligpit_lib::snap::crypto::hex_encode(&proof),
    }))
    .unwrap();
    let (status, _, _) = parse_response(
        &send_raw(
            addr,
            &request_bytes("POST", "/api/hello", &host, Some(&body), Some(&origin)),
        )
        .await,
    );
    assert_eq!(status, 200);
    let meta = protocol::UploadMeta {
        name: name.to_string(),
        mime: "image/jpeg".into(),
        size: data.len() as u64,
        pieces: 1,
    };
    let meta_plain = serde_json::to_vec(&meta).unwrap();
    let sealed_meta =
        protocol::seal_upload_piece(secret, &server_random, &phone, upload_id, 0, 0, &meta_plain)
            .unwrap();
    let piece_body = serde_json::to_vec(&serde_json::json!({
        "upload": ligpit_lib::snap::crypto::hex_encode(upload_id),
        "index": 0,
        "data": ligpit_lib::snap::crypto::hex_encode(&sealed_meta),
    }))
    .unwrap();
    let (status, _, _) = parse_response(
        &send_raw(
            addr,
            &request_bytes(
                "POST",
                "/api/piece",
                &host,
                Some(&piece_body),
                Some(&origin),
            ),
        )
        .await,
    );
    if status != 200 {
        return Err((status, String::new()));
    }
    let sealed_data =
        protocol::seal_upload_piece(secret, &server_random, &phone, upload_id, 1, 1, data).unwrap();
    let data_body = serde_json::to_vec(&serde_json::json!({
        "upload": ligpit_lib::snap::crypto::hex_encode(upload_id),
        "index": 1,
        "data": ligpit_lib::snap::crypto::hex_encode(&sealed_data),
    }))
    .unwrap();
    let (status, _, _) = parse_response(
        &send_raw(
            addr,
            &request_bytes("POST", "/api/piece", &host, Some(&data_body), Some(&origin)),
        )
        .await,
    );
    if status != 200 {
        return Err((status, String::new()));
    }
    Ok(server_random)
}

async fn http_handshake_upload(
    addr: SocketAddr,
    secret: &[u8; 32],
    upload_id: &[u8; 16],
    name: &str,
    data: &[u8],
) -> Result<(String, String), (u16, String)> {
    let server_random = http_upload_pieces(addr, secret, upload_id, name, data).await?;
    let phone = fixed(0x33);
    let (status, _, body) =
        parse_response(&send_raw(addr, &http_done_request(addr, upload_id)).await);
    if status != 200 {
        return Err((status, String::from_utf8_lossy(&body).into_owned()));
    }
    let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let sealed_reply =
        ligpit_lib::snap::crypto::hex_decode(reply["sealed"].as_str().unwrap()).unwrap();
    let opened = protocol::open_upload_reply(
        secret,
        &server_random,
        &phone,
        upload_id,
        protocol::DONE_REPLY_INDEX,
        &sealed_reply,
    )
    .unwrap();
    Ok((
        String::from_utf8_lossy(&body).into_owned(),
        String::from_utf8(opened).unwrap(),
    ))
}

#[test]
fn snap_commands_start_report_stop_follow_vault_and_close() {
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let vault_root = dir.path().join("Vault");
        let vault_two = dir.path().join("VaultTwo");
        let app_data = dir.path().join("app-data");
        std::fs::create_dir_all(&app_data).unwrap();
        ligpit_lib::vault::create_vault(&vault_root).unwrap();
        ligpit_lib::vault::create_vault(&vault_two).unwrap();
        let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
        state.vault_use_existing(&vault_root).unwrap();
        assert_eq!(state.vault_status().state, VaultState::Ready);

        let importer = Arc::new(StateImporter {
            state: Arc::downgrade(&state),
            seen: Mutex::new(Vec::new()),
        });
        let finder = FakeFinder(vec![Ipv4Addr::UNSPECIFIED, Ipv4Addr::new(127, 0, 0, 1)]);
        // Choosing 0.0.0.0 is refused; a private chosen address works.
        let err = state
            .snap_start_core(&finder, importer.clone(), Some(Ipv4Addr::UNSPECIFIED))
            .await
            .unwrap_err();
        assert_eq!(err.code, "badAddress");
        let view = state
            .snap_start_core(&finder, importer.clone(), Some(Ipv4Addr::new(127, 0, 0, 1)))
            .await
            .unwrap();
        assert_eq!(view.lan_address, "127.0.0.1");
        assert!(view.port > 0);
        assert!(view.addresses.iter().any(|a| a == "127.0.0.1"));
        assert!(view
            .url
            .starts_with(&format!("http://127.0.0.1:{}/#", view.port)));
        let (before_fragment, secret_hex) = view.url.split_once('#').unwrap();
        assert!(!before_fragment.contains(secret_hex));
        let debug = format!("{view:?}");
        assert!(
            !debug.contains(secret_hex),
            "SnapSession Debug hides the pairing secret"
        );
        let secret = array32(&ligpit_lib::snap::crypto::hex_decode(secret_hex).unwrap());
        assert!(view.qr_svg.starts_with("<svg"));
        assert!(view.qr_svg.contains("<path"));
        assert!(view.qr_svg.contains("QR code"));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(view.expires_at > now && view.expires_at <= now + 601);
        let status = state.snap_status();
        assert!(status.active);
        assert_eq!(status.uploads, 0);
        assert_eq!(
            serde_json::to_value(status).unwrap()["paired"],
            serde_json::json!(false)
        );

        let addr = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 1), view.port));
        let data = jpeg_fake(30, 20, 300);
        let id1 = fixed_id(0x31);
        let (_, done1) = http_handshake_upload(addr, &secret, &id1, "receipt.jpg", &data)
            .await
            .unwrap();
        assert!(done1.contains("\"name\":\"receipt.jpg\""));
        assert_eq!(
            serde_json::to_value(state.snap_status()).unwrap()["paired"],
            serde_json::json!(true)
        );
        let id2 = fixed_id(0x32);
        let (_, done2) = http_handshake_upload(addr, &secret, &id2, "receipt.jpg", &data)
            .await
            .unwrap();
        assert!(done2.contains("\"ok\":true"));
        {
            let seen = importer.seen.lock().unwrap();
            assert_eq!(seen.len(), 2);
            assert_eq!(seen[0].status, ImportStatus::Imported);
            assert_eq!(seen[1].status, ImportStatus::Duplicate);
            assert_eq!(seen[1].duplicate_of.as_deref(), Some("Inbox/receipt.jpg"));
        }
        assert_eq!(state.snap_status().uploads, 2);
        assert_eq!(
            state.snap_report().names,
            vec!["receipt.jpg".to_string()],
            "a retry of the same photo does not list its name twice"
        );
        assert_eq!(
            std::fs::read_dir(vault_root.join("Inbox")).unwrap().count(),
            1,
            "duplicate adds no second file"
        );
        // Undo removes the photo as it does for a dropped file.
        let first_id = importer.seen.lock().unwrap()[0].id.unwrap();
        let undo = state.undo_import(vec![first_id]).unwrap();
        assert_eq!(undo.removed, vec![first_id]);
        assert_eq!(
            std::fs::read_dir(vault_root.join("Inbox")).unwrap().count(),
            0
        );

        // Switching the Vault stops Phone Snap and closes its port.
        state.vault_use_existing(&vault_two).unwrap();
        assert!(!state.snap_status().active);
        let start = Instant::now();
        while TcpStream::connect(addr).await.is_ok() && start.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(TcpStream::connect(addr).await.is_err(), "old port closed");

        // Starting again, then dropping the app state (app closing) closes it too.
        let importer = Arc::new(StateImporter {
            state: Arc::downgrade(&state),
            seen: Mutex::new(Vec::new()),
        });
        let view = state
            .snap_start_core(&finder, importer, Some(Ipv4Addr::new(127, 0, 0, 1)))
            .await
            .unwrap();
        let addr = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 1), view.port));
        assert!(
            TcpStream::connect(addr).await.is_ok(),
            "restarted server answers"
        );
        state.snap_stop();
        assert!(!state.snap_status().active);
        let start = Instant::now();
        while TcpStream::connect(addr).await.is_ok() && start.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(TcpStream::connect(addr).await.is_err());

        // Drop the whole state with a running session: the port closes.
        let importer = Arc::new(StateImporter {
            state: Arc::downgrade(&state),
            seen: Mutex::new(Vec::new()),
        });
        let view = state
            .snap_start_core(&finder, importer, Some(Ipv4Addr::new(127, 0, 0, 1)))
            .await
            .unwrap();
        let addr = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 1), view.port));
        drop(state);
        let start = Instant::now();
        while TcpStream::connect(addr).await.is_ok() && start.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(TcpStream::connect(addr).await.is_err());
    });
}

#[test]
fn the_window_is_told_how_the_send_stands_and_follows_the_latest_one() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("snap-tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let clock = FakeClock::new();
    let mut session = test_session(&inbox, &temp, clock.clone());
    assert!(!session.report().paired);
    pair(&mut session, &fixed(0x33));
    assert!(session.report().paired);

    // A send given up half way is left behind when the next one begins.
    let data = jpeg_fake(32, 24, 400);
    start_upload(&mut session, &fixed_id(1), "one.jpg", "image/jpeg", &data).unwrap();
    assert_eq!(session.report().receiving, Some(0.0));
    start_upload(&mut session, &fixed_id(2), "two.jpg", "image/jpeg", &data).unwrap();
    clock.advance(Duration::from_secs(9));
    assert_eq!(session.report().receiving, None, "a stalled send");
    send_data_pieces(&mut session, &fixed_id(2), &data).unwrap();
    session.finish_upload(&fixed_id(2)).unwrap();
    assert_eq!(session.report().names, vec!["two.jpg".to_string()]);

    // A file that is not the picture it says it is.
    let words = b"invented words, not a picture".to_vec();
    let refused = upload_whole(&mut session, &fixed_id(3), "x.jpg", "image/jpeg", &words);
    assert_eq!(refused.unwrap_err(), SnapError::UnsupportedType);
    assert_eq!(session.report().refused, Some("notPicture"));
    assert_eq!(session.report().receiving, None);
    start_upload(&mut session, &fixed_id(4), "three.jpg", "image/jpeg", &data).unwrap();
    assert_eq!(session.report().refused, None);
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 1);

    session.stop();
    assert!(!session.report().active);
    assert_eq!(session.report().names.len(), 1);
}

#[test]
fn the_page_the_phone_opens_asks_only_for_what_the_server_has() {
    let page = ligpit_lib::snap::http::phone_html();
    assert!(page.contains("href=\"/app.css\""));
    assert!(page.contains("src=\"/app.js\""));
    assert!(!page.contains("phone.js") && !page.contains("phone.css"));
}

// ---------- Safety findings ----------

#[test]
fn snap_commands_accept_the_apps_managed_state() {
    let dir = tempfile::tempdir().unwrap();
    let app_data = dir.path().join("app-data");
    std::fs::create_dir_all(&app_data).unwrap();
    let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
    let app = tauri::test::mock_builder()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            ligpit_lib::snap::commands::snap_status,
            ligpit_lib::snap::commands::snap_stop
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .expect("mock app");
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .expect("mock webview");
    let invoke = |cmd: &str| {
        tauri::test::get_ipc_response(
            &webview,
            tauri::webview::InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(any(windows, target_os = "android")) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: tauri::ipc::InvokeBody::default(),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
    };
    let response = invoke("snap_status").expect("snap_status finds the app state");
    let status: serde_json::Value = response.deserialize().unwrap();
    assert_eq!(status["active"], serde_json::json!(false));
    assert_eq!(status["uploads"], serde_json::json!(0));
    invoke("snap_stop").expect("snap_stop finds the app state");
}

#[test]
fn slow_import_releases_the_session_lock() {
    struct BlockingImporter {
        started: Arc<(Mutex<bool>, std::sync::Condvar)>,
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }
    impl PhotoImporter for BlockingImporter {
        fn import(&self, source: &Path) -> Result<UploadedSnap, SnapError> {
            {
                let (lock, cvar) = &*self.started;
                *lock.lock().unwrap() = true;
                cvar.notify_all();
            }
            {
                let (lock, cvar) = &*self.release;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = cvar.wait(released).unwrap();
                }
            }
            Ok(UploadedSnap {
                filename: source
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                bytes: std::fs::metadata(source)
                    .map(|meta| meta.len())
                    .unwrap_or(0),
                reply: Vec::new(),
            })
        }
    }
    let started = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let mut options = SessionOptions::new(inbox.clone(), temp.clone());
        options.secret = Some(fixed(0x11));
        options.server_random = Some(fixed(0x22));
        options.clock = Some(FakeClock::new());
        options.importer = Some(Arc::new(BlockingImporter {
            started: started.clone(),
            release: release.clone(),
        }));
        let session = Arc::new(Mutex::new(Session::with_options(options).unwrap()));
        let id = fixed_id(0x5a);
        let data = jpeg_fake(20, 20, 120);
        {
            let mut guard = session.lock().unwrap();
            pair(&mut guard, &fixed(0x33));
            start_upload(&mut guard, &id, "slow.jpg", "image/jpeg", &data).unwrap();
            send_data_pieces(&mut guard, &id, &data).unwrap();
        }
        let server = bind(
            session.clone(),
            Ipv4Addr::new(127, 0, 0, 1),
            ServerConfig::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        let host = addr.to_string();
        let origin = format!("http://{host}");
        let body = serde_json::to_vec(
            &serde_json::json!({"upload": ligpit_lib::snap::crypto::hex_encode(&id)}),
        )
        .unwrap();
        let raw = request_bytes("POST", "/api/done", &host, Some(&body), Some(&origin));
        let done = tokio::spawn(async move { send_raw(addr, &raw).await });
        let start = Instant::now();
        while !*started.0.lock().unwrap() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "import never started"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let lock_free = session.try_lock().is_ok();
        {
            let (lock, cvar) = &*release;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        let response = tokio::time::timeout(Duration::from_secs(5), done)
            .await
            .expect("done finishes")
            .unwrap();
        assert!(lock_free, "import must not hold the session lock");
        assert_eq!(parse_response(&response).0, 200);
        server.shutdown().await;
    });
}

#[test]
fn stop_lets_a_started_import_finish_and_answers_the_phone() {
    let started: ImportSignal = Arc::new((Mutex::new(false), Condvar::new()));
    let release: ImportSignal = Arc::new((Mutex::new(false), Condvar::new()));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let _unblock = ReleaseOnDrop(release.clone());
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let mut options = SessionOptions::new(inbox.clone(), temp.clone());
        options.secret = Some(fixed(0x11));
        options.server_random = Some(fixed(0x22));
        options.clock = Some(FakeClock::new());
        options.importer = Some(Arc::new(GatedImporter {
            inner: Arc::new(ligpit_lib::snap::InboxImporter {
                inbox_dir: inbox.clone(),
            }),
            started: started.clone(),
            release: release.clone(),
        }));
        let session = Arc::new(Mutex::new(Session::with_options(options).unwrap()));
        pair(&mut session.lock().unwrap(), &fixed(0x33));
        let server = bind(
            session.clone(),
            Ipv4Addr::new(127, 0, 0, 1),
            ServerConfig::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        let data = jpeg_fake(24, 18, 180);
        let id = fixed_id(0x5b);
        let server_random = http_upload_pieces(addr, &fixed(0x11), &id, "finish.jpg", &data)
            .await
            .unwrap();
        let raw = http_done_request(addr, &id);
        let done = tokio::spawn(async move { send_raw(addr, &raw).await });
        let start = Instant::now();
        while !*started.0.lock().unwrap() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "import never started"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        {
            let mut guard = session.lock().unwrap();
            guard.stop();
            assert!(!guard.is_active());
            let other = fixed_id(0x5c);
            let sealed = seal_meta(&other, "later.jpg", "image/jpeg", 3, 1);
            assert_eq!(
                guard.open_piece(&other, 0, &sealed).unwrap_err(),
                SnapError::Stopped,
                "no new photo is accepted once stop is asked"
            );
        }
        {
            let (lock, cvar) = &*release;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        let response = tokio::time::timeout(Duration::from_secs(5), done)
            .await
            .expect("done finishes")
            .unwrap();
        let (status, _, body) = parse_response(&response);
        assert_eq!(status, 200);
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let sealed_reply =
            ligpit_lib::snap::crypto::hex_decode(reply["sealed"].as_str().unwrap()).unwrap();
        let opened = protocol::open_upload_reply(
            &fixed(0x11),
            &server_random,
            &fixed(0x33),
            &id,
            protocol::DONE_REPLY_INDEX,
            &sealed_reply,
        )
        .unwrap();
        let text = String::from_utf8(opened).unwrap();
        assert!(text.contains("\"ok\":true"));
        assert!(text.contains("\"name\":\"finish.jpg\""));
        assert_eq!(std::fs::read(inbox.join("finish.jpg")).unwrap(), data);
        assert_eq!(std::fs::read_dir(&temp).unwrap().count(), 0);
        {
            let mut guard = session.lock().unwrap();
            assert!(!guard.is_active());
            assert_eq!(guard.completed_photos(), 1);
            assert_eq!(guard.completed_bytes(), data.len() as u64);
            assert_eq!(guard.upload_count(), 0);
            assert_eq!(guard.report().names, vec!["finish.jpg".to_string()]);
        }
        let start = Instant::now();
        while !server.is_stopped() && start.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(server.is_stopped(), "the listener stops after the import");
        server.shutdown().await;
    });
}

#[test]
fn snap_stop_waits_for_a_started_import_without_freezing_the_window() {
    let started: ImportSignal = Arc::new((Mutex::new(false), Condvar::new()));
    let release: ImportSignal = Arc::new((Mutex::new(false), Condvar::new()));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let _unblock = ReleaseOnDrop(release.clone());
        let dir = tempfile::tempdir().unwrap();
        let vault_root = dir.path().join("Vault");
        let app_data = dir.path().join("app-data");
        std::fs::create_dir_all(&app_data).unwrap();
        ligpit_lib::vault::create_vault(&vault_root).unwrap();
        let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
        state.vault_use_existing(&vault_root).unwrap();
        let importer: Arc<dyn PhotoImporter> = Arc::new(GatedImporter {
            inner: Arc::new(StateImporter {
                state: Arc::downgrade(&state),
                seen: Mutex::new(Vec::new()),
            }),
            started: started.clone(),
            release: release.clone(),
        });
        let finder = FakeFinder(vec![Ipv4Addr::new(127, 0, 0, 1)]);
        let view = state
            .snap_start_core(&finder, importer, Some(Ipv4Addr::new(127, 0, 0, 1)))
            .await
            .unwrap();
        let (_, secret_hex) = view.url.split_once('#').unwrap();
        let secret = array32(&ligpit_lib::snap::crypto::hex_decode(secret_hex).unwrap());
        let addr = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 1), view.port));
        let data = jpeg_fake(30, 20, 300);
        let id = fixed_id(0x5d);
        let server_random = http_upload_pieces(addr, &secret, &id, "waited.jpg", &data)
            .await
            .unwrap();
        let raw = http_done_request(addr, &id);
        let done = tokio::spawn(async move { send_raw(addr, &raw).await });
        let start = Instant::now();
        while !*started.0.lock().unwrap() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "import never started"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let stop_state = state.clone();
        let mut stop = tokio::task::spawn_blocking(move || stop_state.snap_stop());
        let start = Instant::now();
        while state.snap_status().active {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "stop takes the session out before waiting"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!stop.is_finished(), "stop still waits for the import");
        let status =
            tokio::time::timeout(Duration::from_millis(200), async { state.snap_status() })
                .await
                .expect("status answers while stop waits");
        assert!(!status.active);
        {
            let (lock, cvar) = &*release;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        let response = tokio::time::timeout(Duration::from_secs(5), done)
            .await
            .expect("done answers")
            .unwrap();
        let (status, _, body) = parse_response(&response);
        assert_eq!(status, 200);
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let sealed_reply =
            ligpit_lib::snap::crypto::hex_decode(reply["sealed"].as_str().unwrap()).unwrap();
        let opened = protocol::open_upload_reply(
            &secret,
            &server_random,
            &fixed(0x33),
            &id,
            protocol::DONE_REPLY_INDEX,
            &sealed_reply,
        )
        .unwrap();
        let text = String::from_utf8(opened).unwrap();
        assert!(text.contains("\"ok\":true"));
        assert!(text.contains("\"name\":\"waited.jpg\""));
        tokio::time::timeout(Duration::from_secs(5), &mut stop)
            .await
            .expect("stop finishes after the import")
            .unwrap();
        assert_eq!(
            std::fs::read(vault_root.join("Inbox").join("waited.jpg")).unwrap(),
            data
        );
        assert!(!state.snap_status().active);
        let start = Instant::now();
        while TcpStream::connect(addr).await.is_ok() && start.elapsed() < Duration::from_secs(2) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(TcpStream::connect(addr).await.is_err());
    });
}

#[test]
fn repeated_done_during_an_import_waits_for_the_same_answer() {
    struct CountingImporter {
        inner: Arc<dyn PhotoImporter>,
        calls: Arc<AtomicUsize>,
    }
    impl PhotoImporter for CountingImporter {
        fn import(&self, source: &Path) -> Result<UploadedSnap, SnapError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.inner.import(source)
        }
    }
    let started: ImportSignal = Arc::new((Mutex::new(false), Condvar::new()));
    let release: ImportSignal = Arc::new((Mutex::new(false), Condvar::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let _unblock = ReleaseOnDrop(release.clone());
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let mut options = SessionOptions::new(inbox.clone(), temp.clone());
        options.secret = Some(fixed(0x11));
        options.server_random = Some(fixed(0x22));
        options.clock = Some(FakeClock::new());
        options.importer = Some(Arc::new(GatedImporter {
            inner: Arc::new(CountingImporter {
                inner: Arc::new(ligpit_lib::snap::InboxImporter {
                    inbox_dir: inbox.clone(),
                }),
                calls: calls.clone(),
            }),
            started: started.clone(),
            release: release.clone(),
        }));
        let session = Arc::new(Mutex::new(Session::with_options(options).unwrap()));
        pair(&mut session.lock().unwrap(), &fixed(0x33));
        let server = bind(
            session.clone(),
            Ipv4Addr::new(127, 0, 0, 1),
            ServerConfig::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        let data = jpeg_fake(24, 18, 180);
        let id = fixed_id(0x5e);
        let server_random = http_upload_pieces(addr, &fixed(0x11), &id, "twice.jpg", &data)
            .await
            .unwrap();
        let raw = http_done_request(addr, &id);
        let first = tokio::spawn(async move { send_raw(addr, &raw).await });
        let start = Instant::now();
        while !*started.0.lock().unwrap() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "import never started"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let raw = http_done_request(addr, &id);
        let second = tokio::spawn(async move { send_raw(addr, &raw).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !second.is_finished(),
            "a repeated done waits while the first import runs"
        );
        {
            let (lock, cvar) = &*release;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        let first_response = tokio::time::timeout(Duration::from_secs(5), first)
            .await
            .expect("the first done answers")
            .unwrap();
        let second_response = tokio::time::timeout(Duration::from_secs(5), second)
            .await
            .expect("the repeated done answers")
            .unwrap();
        let (first_status, _, first_body) = parse_response(&first_response);
        let (second_status, _, second_body) = parse_response(&second_response);
        assert_eq!(first_status, 200);
        assert_eq!(second_status, 200);
        assert_eq!(
            first_body, second_body,
            "the repeated done repeats the answer"
        );
        let reply: serde_json::Value = serde_json::from_slice(&first_body).unwrap();
        let sealed_reply =
            ligpit_lib::snap::crypto::hex_decode(reply["sealed"].as_str().unwrap()).unwrap();
        let opened = protocol::open_upload_reply(
            &fixed(0x11),
            &server_random,
            &fixed(0x33),
            &id,
            protocol::DONE_REPLY_INDEX,
            &sealed_reply,
        )
        .unwrap();
        assert!(String::from_utf8(opened)
            .unwrap()
            .contains("\"name\":\"twice.jpg\""));
        assert_eq!(calls.load(Ordering::SeqCst), 1, "the import runs once");
        assert_eq!(session.lock().unwrap().completed_photos(), 1);
        assert_eq!(std::fs::read(inbox.join("twice.jpg")).unwrap(), data);
        server.shutdown().await;
    });
}

#[test]
fn replacing_an_open_upload_happens_before_the_session_limits() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let make = |max_photos: usize, max_session_bytes: u64| {
        let mut options = SessionOptions::new(inbox.clone(), temp.clone());
        options.secret = Some(fixed(0x11));
        options.server_random = Some(fixed(0x22));
        options.clock = Some(FakeClock::new());
        options.limits = Limits {
            max_photo_bytes: 200,
            max_photos,
            max_session_bytes,
            max_failed_proofs: 5,
        };
        let mut session = Session::with_options(options).unwrap();
        pair(&mut session, &fixed(0x33));
        session
    };
    let mut bytes = make(10, 300);
    let a = fixed_id(0xb1);
    let b = fixed_id(0xb2);
    let c = fixed_id(0xb3);
    bytes
        .open_piece(&a, 0, &seal_meta(&a, "a.jpg", "image/jpeg", 150, 1))
        .unwrap();
    bytes
        .open_piece(&b, 0, &seal_meta(&b, "b.jpg", "image/jpeg", 100, 1))
        .unwrap();
    bytes
        .open_piece(&c, 0, &seal_meta(&c, "c.jpg", "image/jpeg", 100, 1))
        .unwrap();
    assert_eq!(bytes.upload_count(), 2);
    assert_eq!(
        bytes.finish_upload(&a).unwrap_err(),
        SnapError::UnknownUpload,
        "the oldest open upload made room for the new one"
    );

    let mut photos = make(3, 10_000);
    let done = upload_whole(
        &mut photos,
        &fixed_id(0xb4),
        "done.jpg",
        "image/jpeg",
        &jpeg_fake(20, 20, 60),
    )
    .unwrap();
    assert_eq!(done.filename, "done.jpg");
    let d = fixed_id(0xb5);
    let e = fixed_id(0xb6);
    let f = fixed_id(0xb7);
    photos
        .open_piece(&d, 0, &seal_meta(&d, "d.jpg", "image/jpeg", 50, 1))
        .unwrap();
    photos
        .open_piece(&e, 0, &seal_meta(&e, "e.jpg", "image/jpeg", 50, 1))
        .unwrap();
    photos
        .open_piece(&f, 0, &seal_meta(&f, "f.jpg", "image/jpeg", 50, 1))
        .unwrap();
    assert_eq!(photos.upload_count(), 2);
    assert_eq!(
        photos.finish_upload(&d).unwrap_err(),
        SnapError::UnknownUpload,
        "the oldest open upload made room before the photo count was checked"
    );
}

#[test]
fn connections_are_capped_per_peer_and_default_to_sixteen() {
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let session = session_arc(&inbox, &temp, FakeClock::new());
        let config = ServerConfig {
            max_connections: 16,
            ..ServerConfig::default()
        };
        let server = bind(session.clone(), Ipv4Addr::new(127, 0, 0, 1), config)
            .await
            .unwrap();
        let addr = server.address;
        let host = addr.to_string();
        let _idle = [
            TcpStream::connect(addr).await.unwrap(),
            TcpStream::connect(addr).await.unwrap(),
            TcpStream::connect(addr).await.unwrap(),
            TcpStream::connect(addr).await.unwrap(),
        ];
        tokio::time::sleep(Duration::from_millis(40)).await;
        let mut fifth = TcpStream::connect(addr).await.unwrap();
        let _ = fifth
            .write_all(&request_bytes("GET", "/", &host, None, None))
            .await;
        let mut buf = [0u8; 64];
        let read = tokio::time::timeout(Duration::from_millis(150), fifth.read(&mut buf)).await;
        assert!(
            matches!(read, Ok(Ok(0)) | Ok(Err(_)) | Err(_)),
            "a fifth connection from one peer must be dropped, got {read:?}"
        );
        assert!(
            ServerConfig::default().max_connections >= 16,
            "the default total connection cap must allow about sixteen"
        );
        server.shutdown().await;
    });
}

#[test]
fn unfinished_uploads_are_limited_and_bad_ones_are_removed() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let make = |max_session_bytes: u64| {
        let mut options = SessionOptions::new(inbox.clone(), temp.clone());
        options.secret = Some(fixed(0x11));
        options.server_random = Some(fixed(0x22));
        options.clock = Some(FakeClock::new());
        options.limits = Limits {
            max_photo_bytes: 200,
            max_photos: 10,
            max_session_bytes,
            max_failed_proofs: 5,
        };
        let mut session = Session::with_options(options).unwrap();
        pair(&mut session, &fixed(0x33));
        session
    };
    let mut capped = make(1000);
    let one = fixed_id(0x61);
    let two = fixed_id(0x62);
    let three = fixed_id(0x63);
    capped
        .open_piece(&one, 0, &seal_meta(&one, "one.jpg", "image/jpeg", 150, 1))
        .unwrap();
    capped
        .open_piece(&two, 0, &seal_meta(&two, "two.jpg", "image/jpeg", 100, 1))
        .unwrap();
    let wrong = fixed_id(0x64);
    let plain = serde_json::to_vec(&protocol::UploadMeta {
        name: "wrong.jpg".to_string(),
        mime: "image/jpeg".to_string(),
        size: 50,
        pieces: 1,
    })
    .unwrap();
    let bad = protocol::seal_upload_piece(
        &fixed(0x77),
        &fixed(0x22),
        &fixed(0x33),
        &wrong,
        0,
        0,
        &plain,
    )
    .unwrap();
    assert!(capped.open_piece(&wrong, 0, &bad).is_err());
    assert_eq!(
        capped.upload_count(),
        2,
        "a bad piece must not drop an open photo"
    );
    assert_eq!(
        capped.finish_upload(&one).unwrap_err(),
        SnapError::Incomplete
    );
    assert_eq!(
        capped.finish_upload(&two).unwrap_err(),
        SnapError::Incomplete
    );
    capped
        .open_piece(
            &three,
            0,
            &seal_meta(&three, "three.jpg", "image/jpeg", 50, 1),
        )
        .unwrap();
    assert_eq!(capped.upload_count(), 2);
    assert_eq!(
        capped.finish_upload(&one).unwrap_err(),
        SnapError::UnknownUpload
    );

    let mut bytes = make(200);
    let a = fixed_id(0x71);
    let b = fixed_id(0x72);
    bytes
        .open_piece(&a, 0, &seal_meta(&a, "a.jpg", "image/jpeg", 150, 1))
        .unwrap();
    assert_eq!(
        bytes
            .open_piece(&b, 0, &seal_meta(&b, "b.jpg", "image/jpeg", 100, 1))
            .unwrap_err(),
        SnapError::SessionFull
    );
    assert_eq!(bytes.upload_count(), 1);

    let mut bad = test_session(&inbox, &temp, FakeClock::new());
    pair(&mut bad, &fixed(0x33));
    let id = fixed_id(0x79);
    let junk = b"not an image at all";
    start_upload(&mut bad, &id, "broken.jpg", "image/jpeg", junk).unwrap();
    send_data_pieces(&mut bad, &id, junk).unwrap();
    assert_eq!(
        bad.finish_upload(&id).unwrap_err(),
        SnapError::UnsupportedType
    );
    assert_eq!(bad.upload_count(), 0, "failed photo bytes must be dropped");
    assert_eq!(
        bad.finish_upload(&id).unwrap_err(),
        SnapError::UnknownUpload
    );
}

#[test]
fn snap_start_keeps_temp_and_clear_removes_leftovers_safely() {
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("Vault");
        let app_data = dir.path().join("app-data");
        let snap_tmp = app_data.join("snap-tmp");
        let leftover = snap_tmp.join("snap-old");
        std::fs::create_dir_all(&leftover).unwrap();
        std::fs::write(leftover.join("photo.jpg"), b"leftover").unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), b"keep").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, snap_tmp.join("link")).unwrap();
        ligpit_lib::vault::create_vault(&vault).unwrap();
        let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
        state.vault_use_existing(&vault).unwrap();
        let importer = Arc::new(StateImporter {
            state: Arc::downgrade(&state),
            seen: Mutex::new(Vec::new()),
        });
        let finder = FakeFinder(vec![Ipv4Addr::new(127, 0, 0, 1)]);
        let _view = state
            .snap_start_core(&finder, importer, Some(Ipv4Addr::new(127, 0, 0, 1)))
            .await
            .unwrap();
        assert!(
            leftover.exists(),
            "starting again must not delete a photo being imported"
        );
        ligpit_lib::snap::commands::clear_snap_temp(&snap_tmp);
        assert!(!leftover.exists(), "leftovers are cleared at app start");
        assert!(!snap_tmp.join("link").exists(), "symlink itself is removed");
        assert!(
            outside.join("keep.txt").exists(),
            "symlink target is untouched"
        );
        state.snap_stop();
    });
}

#[test]
fn vault_switch_during_start_does_not_keep_the_session() {
    struct SwitchingFinder {
        state: Arc<AppState>,
        next: std::path::PathBuf,
    }
    impl AddressFinder for SwitchingFinder {
        fn lan_ipv4(&self) -> Vec<Ipv4Addr> {
            self.state.vault_use_existing(&self.next).unwrap();
            vec![Ipv4Addr::new(127, 0, 0, 1)]
        }
    }
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("Vault");
        let other = dir.path().join("Other");
        let app_data = dir.path().join("app-data");
        std::fs::create_dir_all(&app_data).unwrap();
        ligpit_lib::vault::create_vault(&vault).unwrap();
        ligpit_lib::vault::create_vault(&other).unwrap();
        let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
        state.vault_use_existing(&vault).unwrap();
        let importer = Arc::new(StateImporter {
            state: Arc::downgrade(&state),
            seen: Mutex::new(Vec::new()),
        });
        let finder = SwitchingFinder {
            state: state.clone(),
            next: other,
        };
        let result = state
            .snap_start_core(&finder, importer, Some(Ipv4Addr::new(127, 0, 0, 1)))
            .await;
        assert!(result.is_err(), "a stopped start must not become active");
        assert!(!state.snap_status().active);
    });
}

#[test]
fn dropped_server_closes_open_connections_promptly() {
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let session = session_arc(&inbox, &temp, FakeClock::new());
        let server = bind(
            session.clone(),
            Ipv4Addr::new(127, 0, 0, 1),
            ServerConfig::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        let mut silent = TcpStream::connect(addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(server);
        let mut buf = [0u8; 16];
        let read = tokio::time::timeout(Duration::from_millis(900), silent.read(&mut buf)).await;
        assert!(
            matches!(read, Ok(Ok(0)) | Ok(Err(_))),
            "drop must stop connection tasks promptly, got {read:?}"
        );
    });
}

#[test]
fn duplicate_imports_are_listed_by_name_once() {
    struct SameNameImporter;
    impl PhotoImporter for SameNameImporter {
        fn import(&self, source: &Path) -> Result<UploadedSnap, SnapError> {
            Ok(UploadedSnap {
                filename: "receipt.jpg".to_string(),
                bytes: std::fs::metadata(source)
                    .map(|meta| meta.len())
                    .unwrap_or(0),
                reply: Vec::new(),
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let mut options = SessionOptions::new(inbox, temp);
    options.secret = Some(fixed(0x11));
    options.server_random = Some(fixed(0x22));
    options.clock = Some(FakeClock::new());
    options.importer = Some(Arc::new(SameNameImporter));
    let mut session = Session::with_options(options).unwrap();
    pair(&mut session, &fixed(0x33));
    let data = jpeg_fake(20, 20, 120);
    let first = upload_whole(
        &mut session,
        &fixed_id(0x81),
        "first.jpg",
        "image/jpeg",
        &data,
    )
    .unwrap();
    let second = upload_whole(
        &mut session,
        &fixed_id(0x82),
        "second.jpg",
        "image/jpeg",
        &data,
    )
    .unwrap();
    assert_eq!(first.filename, "receipt.jpg");
    assert_eq!(second.filename, "receipt.jpg");
    assert_eq!(session.completed_photos(), 2);
    assert_eq!(session.completed_bytes(), data.len() as u64 * 2);
    assert_eq!(session.report().names, vec!["receipt.jpg".to_string()]);
}

#[test]
fn repeating_done_returns_the_same_sealed_reply_and_counts_once() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let mut session = test_session(&inbox, &temp, FakeClock::new());
    pair(&mut session, &fixed(0x33));
    let id = fixed_id(0x55);
    let data = jpeg_fake(20, 20, 120);
    start_upload(&mut session, &id, "once.jpg", "image/jpeg", &data).unwrap();
    send_data_pieces(&mut session, &id, &data).unwrap();
    let first = session.finish_upload(&id).unwrap();
    let again = session.finish_upload(&id).unwrap();
    assert_eq!(first, again, "a repeated done gets the same reply");
    assert_eq!(session.completed_photos(), 1);
    assert_eq!(session.upload_count(), 0);
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 1);
}

struct ReleasePauseOnDrop(Arc<ligpit_lib::commands::testing::PauseGate>);

impl Drop for ReleasePauseOnDrop {
    fn drop(&mut self) {
        self.0.release();
    }
}

#[test]
fn exit_goes_on_closing_after_a_short_limit_when_a_photo_waits_behind_import_gate() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let vault_root = dir.path().join("Vault");
        let app_data = dir.path().join("app-data");
        std::fs::create_dir_all(&app_data).unwrap();
        ligpit_lib::vault::create_vault(&vault_root).unwrap();
        let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
        state.vault_use_existing(&vault_root).unwrap();
        let importer: Arc<dyn PhotoImporter> = Arc::new(StateImporter {
            state: Arc::downgrade(&state),
            seen: Mutex::new(Vec::new()),
        });
        let finder = FakeFinder(vec![Ipv4Addr::new(127, 0, 0, 1)]);
        let view = state
            .snap_start_core(&finder, importer, Some(Ipv4Addr::new(127, 0, 0, 1)))
            .await
            .unwrap();
        let (_, secret_hex) = view.url.split_once('#').unwrap();
        let secret = array32(&ligpit_lib::snap::crypto::hex_decode(secret_hex).unwrap());
        let addr = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 1), view.port));
        let temp_dir = app_data.join("snap-tmp");

        let blocker_path = dir.path().join("blocker-two.jpg");
        std::fs::write(&blocker_path, jpeg_fake(20, 20, 100)).unwrap();
        let pause = ligpit_lib::commands::testing::pause_next_import("blocker-two");
        let _release_pause = ReleasePauseOnDrop(Arc::clone(&pause));
        let blocker_state = Arc::clone(&state);
        let blocker = std::thread::spawn(move || blocker_state.import_paths(vec![blocker_path]));
        assert!(
            pause.wait_started(Duration::from_secs(5)),
            "the slow add holds import_gate"
        );

        let data = jpeg_fake(30, 20, 300);
        let id = fixed_id(0x61);
        let _ = http_upload_pieces(addr, &secret, &id, "exit-blocked.jpg", &data)
            .await
            .unwrap();
        let raw = http_done_request(addr, &id);
        let done = tokio::spawn(async move { send_raw(addr, &raw).await });
        let start = Instant::now();
        while std::fs::read_dir(&temp_dir)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(true)
        {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "the photo import writes its temp copy before waiting on import_gate"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let (closed_tx, closed_rx) = std::sync::mpsc::channel();
        let exit_state = Arc::clone(&state);
        let exit = std::thread::spawn(move || {
            let started = Instant::now();
            exit_state.close_for_exit();
            let _ = closed_tx.send(started.elapsed());
        });
        let elapsed = match closed_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(elapsed) => elapsed,
            Err(_) => {
                pause.release();
                panic!("close_for_exit waited past the short exit limit");
            }
        };
        assert!(
            elapsed >= Duration::from_secs(1),
            "exit gives a started import a short time before giving up: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "exit gives up after the short limit: {elapsed:?}"
        );
        exit.join().unwrap();
        assert!(!state.snap_status().active);
        let inbox_names = || {
            let mut names: Vec<String> = std::fs::read_dir(vault_root.join("Inbox"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        assert!(
            inbox_names().is_empty(),
            "nothing is half written in Inbox after the limit: {:?}",
            inbox_names()
        );
        assert!(
            std::fs::read_dir(&temp_dir).unwrap().next().is_some(),
            "the temporary photo waits for next-start cleanup"
        );
        ligpit_lib::snap::commands::clear_snap_temp(&temp_dir);
        assert_eq!(
            std::fs::read_dir(&temp_dir).unwrap().count(),
            0,
            "next start clears the temporary photo"
        );
        pause.release();
        let blocker_results = blocker.join().unwrap().unwrap();
        assert!(
            blocker_results
                .iter()
                .all(|result| result.status != ImportStatus::Imported),
            "the abandoned add writes nothing: {blocker_results:?}"
        );
        let _ = tokio::time::timeout(Duration::from_secs(5), done).await;
        assert!(
            inbox_names().is_empty(),
            "the abandoned photo is never copied into Inbox"
        );
    });
}

#[test]
fn a_quick_import_still_finishes_and_answers_the_phone_at_exit() {
    let started: ImportSignal = Arc::new((Mutex::new(false), Condvar::new()));
    let release: ImportSignal = Arc::new((Mutex::new(false), Condvar::new()));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let _unblock = ReleaseOnDrop(release.clone());
        let dir = tempfile::tempdir().unwrap();
        let vault_root = dir.path().join("Vault");
        let app_data = dir.path().join("app-data");
        std::fs::create_dir_all(&app_data).unwrap();
        ligpit_lib::vault::create_vault(&vault_root).unwrap();
        let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
        state.vault_use_existing(&vault_root).unwrap();
        let importer: Arc<dyn PhotoImporter> = Arc::new(GatedImporter {
            inner: Arc::new(StateImporter {
                state: Arc::downgrade(&state),
                seen: Mutex::new(Vec::new()),
            }),
            started: started.clone(),
            release: release.clone(),
        });
        let finder = FakeFinder(vec![Ipv4Addr::new(127, 0, 0, 1)]);
        let view = state
            .snap_start_core(&finder, importer, Some(Ipv4Addr::new(127, 0, 0, 1)))
            .await
            .unwrap();
        let (_, secret_hex) = view.url.split_once('#').unwrap();
        let secret = array32(&ligpit_lib::snap::crypto::hex_decode(secret_hex).unwrap());
        let addr = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 1), view.port));
        let data = jpeg_fake(24, 18, 180);
        let id = fixed_id(0x62);
        let server_random = http_upload_pieces(addr, &secret, &id, "exit-quick.jpg", &data)
            .await
            .unwrap();
        let raw = http_done_request(addr, &id);
        let done = tokio::spawn(async move { send_raw(addr, &raw).await });
        let start = Instant::now();
        while !*started.0.lock().unwrap() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "import never started"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (closed_tx, closed_rx) = std::sync::mpsc::channel();
        let exit_state = Arc::clone(&state);
        let exit = std::thread::spawn(move || {
            exit_state.close_for_exit();
            let _ = closed_tx.send(());
        });
        assert!(
            closed_rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "exit still waits for a quick started import"
        );
        {
            let (lock, cvar) = &*release;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        let response = tokio::time::timeout(Duration::from_secs(5), done)
            .await
            .expect("done answers at exit")
            .unwrap();
        let (status, _, body) = parse_response(&response);
        assert_eq!(status, 200);
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let sealed_reply =
            ligpit_lib::snap::crypto::hex_decode(reply["sealed"].as_str().unwrap()).unwrap();
        let opened = protocol::open_upload_reply(
            &secret,
            &server_random,
            &fixed(0x33),
            &id,
            protocol::DONE_REPLY_INDEX,
            &sealed_reply,
        )
        .unwrap();
        let text = String::from_utf8(opened).unwrap();
        assert!(text.contains("\"ok\":true"));
        assert!(text.contains("\"name\":\"exit-quick.jpg\""));
        closed_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("exit finishes after the import");
        exit.join().unwrap();
        assert_eq!(
            std::fs::read(vault_root.join("Inbox/exit-quick.jpg")).unwrap(),
            data
        );
        assert_eq!(
            std::fs::read_dir(app_data.join("snap-tmp"))
                .unwrap()
                .count(),
            0
        );
        assert!(!state.snap_status().active);
    });
}

struct PanicsOnImport;

impl PhotoImporter for PanicsOnImport {
    fn import(&self, _source: &Path) -> Result<UploadedSnap, SnapError> {
        panic!("made-up panic in photo import");
    }
}

#[test]
fn one_import_that_panics_never_leaves_stop_waiting_for_ever() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let mut options = SessionOptions::new(inbox, temp);
    options.secret = Some(fixed(0x11));
    options.server_random = Some(fixed(0x22));
    options.clock = Some(FakeClock::new());
    options.importer = Some(Arc::new(PanicsOnImport));
    let mut session = Session::with_options(options).unwrap();
    pair(&mut session, &fixed(0x33));
    let id = fixed_id(0x63);
    let data = jpeg_fake(20, 20, 120);
    start_upload(&mut session, &id, "panic.jpg", "image/jpeg", &data).unwrap();
    send_data_pieces(&mut session, &id, &data).unwrap();
    let panicked =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.finish_upload(&id)));
    assert!(panicked.is_err(), "the test importer panics");
    assert!(
        !session.has_pending_uploads(),
        "a panicking import must clear its pending slot so stop cannot wait for ever"
    );
    session.stop();
    assert!(
        !session.has_pending_uploads(),
        "stop has nothing left to wait for after a panic"
    );
}

#[test]
fn a_panicking_import_removes_its_temporary_photo() {
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("Inbox");
    let temp = dir.path().join("tmp");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let mut options = SessionOptions::new(inbox, temp.clone());
    options.secret = Some(fixed(0x11));
    options.server_random = Some(fixed(0x22));
    options.clock = Some(FakeClock::new());
    options.importer = Some(Arc::new(PanicsOnImport));
    let mut session = Session::with_options(options).unwrap();
    pair(&mut session, &fixed(0x33));
    let id = fixed_id(0x65);
    let data = jpeg_fake(20, 20, 120);
    start_upload(&mut session, &id, "panic-temp.jpg", "image/jpeg", &data).unwrap();
    send_data_pieces(&mut session, &id, &data).unwrap();
    let panicked =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.finish_upload(&id)));
    assert!(panicked.is_err(), "the test importer panics");
    assert_eq!(
        std::fs::read_dir(&temp).unwrap().count(),
        0,
        "a panicking import must not leave its temporary photo behind"
    );
}

fn process_rss_kb() -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

#[test]
#[ignore = "max size half-finished uploads and slow connections; run with --ignored --nocapture"]
fn memory_with_half_finished_uploads_and_strangers_stays_bounded() {
    let rt = runtime();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("Inbox");
        let temp = dir.path().join("tmp");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let session = session_arc(&inbox, &temp, FakeClock::new());
        // On this machine loopback only has 127.0.0.1, and one peer may hold
        // at most four connections, so four is the whole allowance.
        let config = ServerConfig {
            max_connections: 4,
            ..ServerConfig::default()
        };
        let server = bind(session.clone(), Ipv4Addr::new(127, 0, 0, 1), config)
            .await
            .unwrap();
        let addr = server.address;
        let host = addr.to_string();
        let before = process_rss_kb();
        let (completed_bytes, pieces) = {
            let mut guard = session.lock().unwrap();
            pair(&mut guard, &fixed(0x33));
            let mut completed_bytes = 0u64;
            for n in 1..=8u8 {
                let id = fixed_id(n);
                let data = jpeg_fake(32, 24, 1_300_000);
                let photo = upload_whole(
                    &mut guard,
                    &id,
                    &format!("done-{n}.jpg"),
                    "image/jpeg",
                    &data,
                )
                .unwrap();
                completed_bytes += photo.bytes;
            }
            assert_eq!(guard.completed_photos(), 8);
            assert_eq!(guard.completed_bytes(), completed_bytes);
            for n in 9..=62u8 {
                let id = fixed_id(n);
                guard
                    .open_piece(
                        &id,
                        0,
                        &seal_meta(&id, &format!("tiny-{n}.jpg"), "image/jpeg", 10, 1),
                    )
                    .unwrap();
            }
            let pieces = protocol::pieces_for_size(protocol::MAX_PHOTO_BYTES);
            assert_eq!(pieces, 80);
            for (n, name) in [(63u8, "half-a.jpg"), (64u8, "half-b.jpg")] {
                let id = fixed_id(n);
                let meta = protocol::UploadMeta {
                    name: name.to_string(),
                    mime: "image/jpeg".to_string(),
                    size: protocol::MAX_PHOTO_BYTES,
                    pieces,
                };
                let plain = serde_json::to_vec(&meta).unwrap();
                let sealed = seal_data(&id, 0, 0, &plain);
                guard.open_piece(&id, 0, &sealed).unwrap();
            }
            assert_eq!(guard.upload_count(), 2);
            let too_many = fixed_id(65);
            assert_eq!(
                guard
                    .open_piece(
                        &too_many,
                        0,
                        &seal_meta(&too_many, "one-more.jpg", "image/jpeg", 10, 1)
                    )
                    .unwrap_err(),
                SnapError::TooManyPhotos,
                "sixty-four remembered upload ids fill the id cap"
            );
            assert_eq!(guard.completed_photos() + guard.upload_count(), 10);
            assert!(
                completed_bytes + 2 * protocol::MAX_PHOTO_BYTES
                    <= protocol::MAX_SESSION_BYTES
            );
            assert!(
                protocol::MAX_SESSION_BYTES
                    - (completed_bytes + 2 * protocol::MAX_PHOTO_BYTES)
                    < 100_000,
                "the open photos take the session close to its byte cap"
            );
            let plain = vec![0x5a_u8; protocol::PIECE_PLAIN_MAX];
            for n in [63u8, 64u8] {
                let id = fixed_id(n);
                for index in 0..(pieces - 1) {
                    let sealed = seal_data(&id, index + 1, pieces, &plain);
                    guard.open_piece(&id, index + 1, &sealed).unwrap();
                }
            }
            (completed_bytes, pieces)
        };
        let upload_peak = process_rss_kb();

        let mut strangers = Vec::new();
        let body_length = 600 * 1024;
        let partial_body = 580 * 1024;
        for index in 0..4 {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            if index < 2 {
                stream
                    .write_all(
                        format!(
                            "POST /api/piece HTTP/1.1\r\nHost: {host}\r\nContent-Length: {body_length}\r\nX: "
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            } else {
                let mut request = format!(
                    "POST /api/piece HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {body_length}\r\n\r\n"
                )
                .into_bytes();
                request.extend(std::iter::repeat_n(b'x', partial_body));
                stream.write_all(&request).await.unwrap();
            }
            strangers.push(stream);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        let combined_peak = process_rss_kb();

        session.lock().unwrap().stop();
        drop(strangers);
        server.shutdown().await;
        drop(session);
        tokio::time::sleep(Duration::from_millis(150)).await;
        let after_stop = process_rss_kb();

        if let (Some(before), Some(upload_peak), Some(combined_peak), Some(after_stop)) =
            (before, upload_peak, combined_peak, after_stop)
        {
            let upload_growth = upload_peak.saturating_sub(before);
            let peak_growth = combined_peak.saturating_sub(before);
            let stopped_growth = after_stop.saturating_sub(before);
            eprintln!(
                "snap memory: rss_before_kb={before} rss_after_upload_kb={upload_peak} rss_peak_kb={combined_peak} rss_after_stop_kb={after_stop} upload_growth_kb={upload_growth} peak_growth_kb={peak_growth} after_stop_growth_kb={stopped_growth} completed_photos=8 completed_bytes={completed_bytes} open_uploads=2 half_pieces={}/{} max_upload_ids=64 slow_connections=4 max_connections=4",
                pieces - 1,
                pieces
            );
            assert!(
                peak_growth <= 64 * 1024,
                "max uploads and slow connections grew memory by {peak_growth} KB over the 64 MB guard"
            );
            assert!(
                stopped_growth <= 16 * 1024,
                "memory stayed {stopped_growth} KB over the start after stopping, over the 16 MB guard"
            );
        } else {
            eprintln!("snap memory: process rss unavailable on this platform");
        }
    });
}

#[test]
fn a_panicking_import_over_http_lets_snap_stop_finish() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let vault_root = dir.path().join("Vault");
        let app_data = dir.path().join("app-data");
        std::fs::create_dir_all(&app_data).unwrap();
        ligpit_lib::vault::create_vault(&vault_root).unwrap();
        let state = Arc::new(AppState::new(&app_data, Arc::new(QuietEngine)));
        state.vault_use_existing(&vault_root).unwrap();
        let importer: Arc<dyn PhotoImporter> = Arc::new(PanicsOnImport);
        let finder = FakeFinder(vec![Ipv4Addr::new(127, 0, 0, 1)]);
        let view = state
            .snap_start_core(&finder, importer, Some(Ipv4Addr::new(127, 0, 0, 1)))
            .await
            .unwrap();
        let (_, secret_hex) = view.url.split_once('#').unwrap();
        let secret = array32(&ligpit_lib::snap::crypto::hex_decode(secret_hex).unwrap());
        let addr = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 1), view.port));
        let data = jpeg_fake(20, 20, 120);
        let id = fixed_id(0x64);
        let _ = http_upload_pieces(addr, &secret, &id, "panic-http.jpg", &data)
            .await
            .unwrap();
        let raw = http_done_request(addr, &id);
        let _ = tokio::time::timeout(Duration::from_secs(5), send_raw(addr, &raw))
            .await
            .expect("done answers after the panic");
        let stop_state = Arc::clone(&state);
        let stop = tokio::task::spawn_blocking(move || stop_state.snap_stop());
        tokio::time::timeout(Duration::from_secs(5), stop)
            .await
            .expect("snap_stop returns after a panicking import")
            .unwrap();
        assert!(!state.snap_status().active);
    });
}
