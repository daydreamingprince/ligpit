//! Locked PDFs that open with the right password. Every file here is invented in memory.

mod common;

use common::pdf_clean_fixtures::{
    add_helvetica, escape_text, page_object, save_classic, stream_text,
};
use common::pdf_clean_support::{assert_marker_absent, pdfium_page_texts};
use ligpit_lib::pdf::clean::{
    clean_pdf_join, pdf_losses, CleanRefusalCode, JoinPage, PdfLoss, PdfSource,
};
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
use lopdf::{
    dictionary, Document, EncryptionState, EncryptionVersion, LoadOptions, Object, ObjectId,
    Permissions,
};
use std::collections::BTreeMap;
use std::sync::Arc;

const PAGE_MARKERS: [&str; 3] = [
    "LOCKED-PAGE-ONE-MARK",
    "LOCKED-PAGE-TWO-MARK",
    "LOCKED-PAGE-THREE-MARK",
];
const NOTE_MARKER: &str = "LOCKED-NOTE-MARK";
const USER_PASSWORD: &str = "made-up-user-password";
const OWNER_PASSWORD: &str = "made-up-owner-password";
const WRONG_PASSWORD: &str = "made-up-wrong-password";

#[derive(Clone, Copy)]
enum LockKind {
    Rc4,
    Aes128,
    Aes256,
}

fn locked_document(version: &str, with_note: bool) -> (Document, [ObjectId; 3]) {
    let mut doc = Document::with_version(version);
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let mut page_ids = Vec::new();
    let mut kids = Vec::new();
    for marker in PAGE_MARKERS {
        let content = doc.add_object(stream_text(&format!(
            "BT /F1 16 Tf 48 735 Td ({}) Tj ET",
            escape_text(marker)
        )));
        let page = doc.add_object(page_object(
            pages_id,
            Some(dictionary! { "Font" => dictionary! { "F1" => font } }.into()),
            Object::Reference(content),
            None,
        ));
        kids.push(Object::Reference(page));
        page_ids.push(page);
    }
    if with_note {
        let note = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Text",
            "Rect" => vec![72.into(), 540.into(), 96.into(), 564.into()],
            "Contents" => Object::string_literal(NOTE_MARKER),
            "T" => Object::string_literal("Made Up Author"),
        });
        let first_page = page_ids[0];
        let Some(Object::Dictionary(page)) = doc.objects.get_mut(&first_page) else {
            panic!("page is a dictionary");
        };
        page.set("Annots", Object::Array(vec![Object::Reference(note)]));
    }
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => PAGE_MARKERS.len() as i64,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    // PDF encryption needs a file identifier before it can derive its key.
    doc.trailer.set(
        "ID",
        Object::Array(vec![
            Object::string_literal("0123456789abcdef"),
            Object::string_literal("fedcba9876543210"),
        ]),
    );
    let page_ids: [ObjectId; 3] = page_ids.try_into().expect("three page ids");
    (doc, page_ids)
}

fn save_plain(with_note: bool) -> Vec<u8> {
    let (mut doc, _) = locked_document("1.7", with_note);
    save_classic(&mut doc)
}

fn build_locked(kind: LockKind, with_note: bool, user_password: &str) -> Vec<u8> {
    let (mut doc, _) = locked_document(
        match kind {
            LockKind::Rc4 => "1.4",
            LockKind::Aes128 => "1.7",
            LockKind::Aes256 => "2.0",
        },
        with_note,
    );
    let file_key = [0x5Au8; 32];
    let state = match kind {
        LockKind::Rc4 => {
            let version = EncryptionVersion::V2 {
                document: &doc,
                owner_password: OWNER_PASSWORD,
                user_password,
                key_length: 128,
                permissions: Permissions::all(),
            };
            EncryptionState::try_from(version).expect("RC4 encryption state")
        }
        LockKind::Aes128 => {
            let mut filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
            filters.insert(b"StdCF".to_vec(), Arc::new(Aes128CryptFilter));
            let version = EncryptionVersion::V4 {
                document: &doc,
                encrypt_metadata: true,
                crypt_filters: filters,
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: OWNER_PASSWORD,
                user_password,
                permissions: Permissions::all(),
            };
            EncryptionState::try_from(version).expect("AES-128 encryption state")
        }
        LockKind::Aes256 => {
            let mut filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
            filters.insert(b"StdCF".to_vec(), Arc::new(Aes256CryptFilter));
            let version = EncryptionVersion::V5 {
                encrypt_metadata: true,
                crypt_filters: filters,
                file_encryption_key: &file_key,
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: OWNER_PASSWORD,
                user_password,
                permissions: Permissions::all(),
            };
            EncryptionState::try_from(version).expect("AES-256 encryption state")
        }
    };
    doc.encrypt(&state).expect("invented document encrypts");
    save_classic(&mut doc)
}

fn strict_doc(bytes: &[u8]) -> Document {
    Document::load_mem_with_options(
        bytes,
        LoadOptions {
            strict: true,
            ..LoadOptions::default()
        },
    )
    .expect("strict load of finished PDF")
}

fn assert_unlocked(bytes: &[u8], context: &str) -> Document {
    let doc = strict_doc(bytes);
    assert!(
        !doc.is_encrypted(),
        "{context}: finished file still reports a lock"
    );
    assert!(
        !doc.was_encrypted(),
        "{context}: finished file was built from encrypted data"
    );
    assert!(
        doc.trailer.get(b"Encrypt").is_err(),
        "{context}: finished trailer still has Encrypt"
    );
    doc
}

fn mutate_once(source: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len(), "mutation keeps byte length");
    let places: Vec<usize> = source
        .windows(from.len())
        .enumerate()
        .filter_map(|(index, window)| (window == from).then_some(index))
        .collect();
    assert_eq!(
        places.len(),
        1,
        "expected one occurrence of {:?}, found {:?}",
        String::from_utf8_lossy(from),
        places.len()
    );
    let mut changed = source.to_vec();
    changed[places[0]..places[0] + from.len()].copy_from_slice(to);
    changed
}

#[test]
fn a_locked_paper_opens_with_the_right_password_and_the_copy_is_unlocked() {
    let locked = build_locked(LockKind::Rc4, false, USER_PASSWORD);
    let keep = [JoinPage::new(0, 0), JoinPage::new(0, 2)];

    let missing = clean_pdf_join(&[PdfSource::new(&locked)], &keep).unwrap_err();
    assert_eq!(missing.code, CleanRefusalCode::EncryptedSource);
    assert!(
        missing.detail.contains("needs a password"),
        "missing password detail was {:?}",
        missing.detail
    );

    let wrong = clean_pdf_join(
        &[PdfSource {
            bytes: &locked,
            password: Some(WRONG_PASSWORD),
        }],
        &keep,
    )
    .unwrap_err();
    assert_eq!(wrong.code, CleanRefusalCode::EncryptedSource);
    assert!(
        wrong.detail.contains("did not open"),
        "wrong password detail was {:?}",
        wrong.detail
    );
    assert_ne!(wrong.detail, missing.detail);

    for password in [USER_PASSWORD, OWNER_PASSWORD] {
        let source = PdfSource {
            bytes: &locked,
            password: Some(password),
        };
        assert_eq!(
            pdf_losses(&source).expect("losses read with the right password"),
            vec![PdfLoss::Password]
        );
        let output = clean_pdf_join(&[source], &keep).expect("right password opens and cleans");
        assert_eq!(output.source_losses, vec![vec![PdfLoss::Password]]);
        assert_unlocked(&output.bytes, password);
        assert_eq!(strict_doc(&output.bytes).get_pages().len(), 2);
        assert!(pdf_losses(&PdfSource::new(&output.bytes))
            .expect("finished file has losses read")
            .is_empty());
        assert_marker_absent(&output.bytes, PAGE_MARKERS[1], "locked middle page removed");
        let texts = pdfium_page_texts(&output.bytes);
        assert_eq!(texts.len(), 2);
        assert!(texts[0].contains(PAGE_MARKERS[0]), "{texts:?}");
        assert!(texts[1].contains(PAGE_MARKERS[2]), "{texts:?}");
        assert!(
            !texts.iter().any(|text| text.contains(PAGE_MARKERS[1])),
            "{texts:?}"
        );
    }
}

#[test]
fn locked_papers_report_their_losses_only_with_the_right_password() {
    let locked = build_locked(LockKind::Rc4, true, USER_PASSWORD);
    let missing = pdf_losses(&PdfSource::new(&locked)).unwrap_err();
    assert_eq!(missing.code, CleanRefusalCode::EncryptedSource);
    assert!(
        missing.detail.contains("needs a password"),
        "missing password detail was {:?}",
        missing.detail
    );
    let wrong = pdf_losses(&PdfSource {
        bytes: &locked,
        password: Some(WRONG_PASSWORD),
    })
    .unwrap_err();
    assert_eq!(wrong.code, CleanRefusalCode::EncryptedSource);
    assert!(
        wrong.detail.contains("did not open"),
        "wrong password detail was {:?}",
        wrong.detail
    );

    let source = PdfSource {
        bytes: &locked,
        password: Some(USER_PASSWORD),
    };
    assert_eq!(
        pdf_losses(&source).expect("right password reads losses"),
        vec![PdfLoss::Notes, PdfLoss::Password]
    );
    let plain = save_plain(true);
    let output = clean_pdf_join(
        &[source, PdfSource::new(&plain)],
        &[JoinPage::new(0, 0), JoinPage::new(1, 0)],
    )
    .expect("locked and plain sources join");
    assert_eq!(
        output.source_losses,
        vec![
            vec![PdfLoss::Notes, PdfLoss::Password],
            vec![PdfLoss::Notes],
        ]
    );
    assert_unlocked(&output.bytes, "multi-source");
    assert_eq!(strict_doc(&output.bytes).get_pages().len(), 2);
    assert_marker_absent(&output.bytes, NOTE_MARKER, "locked note dropped");
    let texts = pdfium_page_texts(&output.bytes);
    assert_eq!(texts.len(), 2);
    for text in &texts {
        assert!(text.contains(PAGE_MARKERS[0]), "{texts:?}");
    }
}

#[test]
fn rc4_and_aes_locked_papers_open_with_the_right_password() {
    let keep = [JoinPage::new(0, 0), JoinPage::new(0, 2)];
    for (kind, label) in [
        (LockKind::Rc4, "rc4-128"),
        (LockKind::Aes128, "aes-128"),
        (LockKind::Aes256, "aes-256"),
    ] {
        let locked = build_locked(kind, false, USER_PASSWORD);
        let refusal = clean_pdf_join(&[PdfSource::new(&locked)], &keep).unwrap_err();
        assert_eq!(
            refusal.code,
            CleanRefusalCode::EncryptedSource,
            "{label}: {refusal:?}"
        );
        assert!(
            refusal.detail.contains("needs a password"),
            "{label}: {refusal:?}"
        );
        for password in [USER_PASSWORD, OWNER_PASSWORD] {
            let output = clean_pdf_join(
                &[PdfSource {
                    bytes: &locked,
                    password: Some(password),
                }],
                &keep,
            )
            .expect("right password opens and cleans");
            assert_eq!(
                output.source_losses,
                vec![vec![PdfLoss::Password]],
                "{label} with {password}"
            );
            assert_unlocked(&output.bytes, label);
            let texts = pdfium_page_texts(&output.bytes);
            assert_eq!(texts.len(), 2, "{label}: {texts:?}");
            assert!(texts[0].contains(PAGE_MARKERS[0]), "{label}: {texts:?}");
            assert!(texts[1].contains(PAGE_MARKERS[2]), "{label}: {texts:?}");
            assert_marker_absent(&output.bytes, PAGE_MARKERS[1], label);
        }
    }
}

#[test]
fn a_paper_that_needs_no_password_still_cleans_and_reports_its_loss() {
    let locked = build_locked(LockKind::Rc4, false, "");
    assert_eq!(
        pdf_losses(&PdfSource::new(&locked)).expect("empty user password opens"),
        vec![PdfLoss::Password]
    );
    let output = clean_pdf_join(&[PdfSource::new(&locked)], &[JoinPage::new(0, 0)])
        .expect("empty user password opens and cleans");
    assert_eq!(output.source_losses, vec![vec![PdfLoss::Password]]);
    assert_unlocked(&output.bytes, "empty password");
    assert_eq!(strict_doc(&output.bytes).get_pages().len(), 1);
    assert_marker_absent(
        &output.bytes,
        PAGE_MARKERS[1],
        "empty password removed page",
    );
    let texts = pdfium_page_texts(&output.bytes);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains(PAGE_MARKERS[0]), "{texts:?}");
}

#[test]
fn unsupported_locks_are_refused_with_a_clear_reason() {
    let rc4 = build_locked(LockKind::Rc4, false, USER_PASSWORD);
    let handler = mutate_once(&rc4, b"/Filter/Standard", b"/Filter/Invented");
    let refusal = clean_pdf_join(
        &[PdfSource {
            bytes: &handler,
            password: Some(USER_PASSWORD),
        }],
        &[JoinPage::new(0, 0)],
    )
    .unwrap_err();
    assert_eq!(refusal.code, CleanRefusalCode::EncryptedSource);
    assert!(
        refusal.detail.contains("Invented"),
        "handler detail was {:?}",
        refusal.detail
    );
    assert!(
        refusal.detail.contains("Standard") && refusal.detail.contains("supported"),
        "handler detail was {:?}",
        refusal.detail
    );

    let version = mutate_once(&rc4, b"/V 2", b"/V 9");
    let source = PdfSource {
        bytes: &version,
        password: Some(USER_PASSWORD),
    };
    let refusal = clean_pdf_join(&[source], &[JoinPage::new(0, 0)]).unwrap_err();
    assert_eq!(refusal.code, CleanRefusalCode::EncryptedSource);
    assert!(
        refusal.detail.contains("version 9") && refusal.detail.contains("supported"),
        "version detail was {:?}",
        refusal.detail
    );
    let loss_refusal = pdf_losses(&source).unwrap_err();
    assert_eq!(loss_refusal, refusal);

    let aes = build_locked(LockKind::Aes128, false, USER_PASSWORD);
    let bad_cfm = mutate_once(&aes, b"/CFM/AESV2", b"/CFM/BOGUS");
    let refusal = clean_pdf_join(
        &[PdfSource {
            bytes: &bad_cfm,
            password: Some(USER_PASSWORD),
        }],
        &[JoinPage::new(0, 0)],
    )
    .unwrap_err();
    assert_eq!(refusal.code, CleanRefusalCode::EncryptedSource);
    assert!(
        refusal.detail.contains("BOGUS")
            && refusal.detail.contains("crypt filter")
            && refusal.detail.contains("supported"),
        "crypt filter method detail was {:?}",
        refusal.detail
    );

    let missing_filter = mutate_once(&aes, b"/StmF/StdCF", b"/StmF/NoNam");
    let refusal = clean_pdf_join(
        &[PdfSource {
            bytes: &missing_filter,
            password: Some(USER_PASSWORD),
        }],
        &[JoinPage::new(0, 0)],
    )
    .unwrap_err();
    assert_eq!(refusal.code, CleanRefusalCode::EncryptedSource);
    assert!(
        refusal.detail.contains("NoNam")
            && refusal.detail.contains("crypt filter")
            && refusal.detail.contains("supported"),
        "crypt filter name detail was {:?}",
        refusal.detail
    );
}
