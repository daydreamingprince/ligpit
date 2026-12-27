//! What a new file would lose, reported for each source PDF.
//! Every document here is invented in memory.

mod common;

use common::pdf_clean_fixtures::{
    add_helvetica, escape_text, page_object, save, save_classic, stream_text,
};
use ligpit_lib::pdf::clean::{
    clean_pdf_join, pdf_losses, CleanRefusalCode, JoinPage, PdfLoss, PdfSource,
};
use lopdf::{
    dictionary, Document, EncryptionState, EncryptionVersion, Object, ObjectId, Permissions,
};

struct Base {
    doc: Document,
    catalog: ObjectId,
    pages: Vec<ObjectId>,
}

fn base_doc(pages: usize) -> Base {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = add_helvetica(&mut doc);
    let mut page_ids = Vec::new();
    let mut kids = Vec::new();
    for index in 0..pages {
        let content = doc.add_object(stream_text(&format!(
            "BT /F1 16 Tf 48 735 Td ({}) Tj ET",
            escape_text(&format!("PLAIN-LOSS-PAGE-{}", index + 1))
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
    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages as i64,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    Base {
        doc,
        catalog,
        pages: page_ids,
    }
}

fn add_annots(doc: &mut Document, page: ObjectId, annots: Vec<Object>) {
    let Some(Object::Dictionary(dict)) = doc.objects.get_mut(&page) else {
        panic!("page is a dictionary");
    };
    let mut all = match dict.get(b"Annots").ok() {
        Some(Object::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    all.extend(annots);
    dict.set("Annots", Object::Array(all));
}

fn set_catalog(doc: &mut Document, catalog: ObjectId, key: &str, value: impl Into<Object>) {
    let Some(Object::Dictionary(dict)) = doc.objects.get_mut(&catalog) else {
        panic!("catalog is a dictionary");
    };
    dict.set(key, value);
}

fn add_text_field(doc: &mut Document, catalog: ObjectId, page: ObjectId, value: Option<Object>) {
    let mut field = dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal("MadeUpTextField"),
        "Rect" => vec![72.into(), 600.into(), 300.into(), 630.into()],
        "F" => 4,
    };
    if let Some(value) = value {
        field.set("V", value);
    }
    let field_id = doc.add_object(field);
    add_annots(doc, page, vec![Object::Reference(field_id)]);
    let acroform = doc.add_object(dictionary! {
        "Fields" => vec![Object::Reference(field_id)],
    });
    set_catalog(doc, catalog, "AcroForm", Object::Reference(acroform));
}

fn add_inherited_field(doc: &mut Document, catalog: ObjectId, page: ObjectId) {
    let parent_id = doc.new_object_id();
    let widget_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "Parent" => Object::Reference(parent_id),
        "Rect" => vec![72.into(), 560.into(), 300.into(), 590.into()],
        "F" => 4,
    });
    doc.objects.insert(
        parent_id,
        dictionary! {
            "FT" => "Tx",
            "T" => Object::string_literal("MadeUpParentField"),
            "V" => Object::string_literal("MadeUpInheritedAnswer"),
            "Kids" => vec![Object::Reference(widget_id)],
        }
        .into(),
    );
    add_annots(doc, page, vec![Object::Reference(widget_id)]);
    let acroform = doc.add_object(dictionary! {
        "Fields" => vec![Object::Reference(parent_id)],
    });
    set_catalog(doc, catalog, "AcroForm", Object::Reference(acroform));
}

fn add_signature(doc: &mut Document, catalog: ObjectId, page: ObjectId) {
    let value = doc.add_object(dictionary! {
        "Type" => "Sig",
        "Filter" => "Adobe.PPKLite",
        "ByteRange" => vec![0.into(), 120.into(), 240.into(), 0.into()],
        "Contents" => Object::String(vec![1, 2, 3, 4], lopdf::StringFormat::Hexadecimal),
    });
    let field_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Sig",
        "T" => Object::string_literal("MadeUpSignatureField"),
        "V" => Object::Reference(value),
        "Rect" => vec![350.into(), 600.into(), 500.into(), 630.into()],
        "F" => 4,
    });
    add_annots(doc, page, vec![Object::Reference(field_id)]);
    let acroform = doc.add_object(dictionary! {
        "Fields" => vec![Object::Reference(field_id)],
    });
    set_catalog(doc, catalog, "AcroForm", Object::Reference(acroform));
}

fn add_attachment(doc: &mut Document, catalog: ObjectId) {
    let body = doc.add_object(lopdf::Stream::new(
        dictionary! {
            "Type" => "EmbeddedFile",
            "Subtype" => "text#2Fplain",
        },
        b"MADE-UP-ATTACHMENT-BODY".to_vec(),
    ));
    let filespec = doc.add_object(dictionary! {
        "Type" => "Filespec",
        "F" => Object::string_literal("made-up-attachment.txt"),
        "UF" => Object::string_literal("made-up-attachment.txt"),
        "EF" => dictionary! { "F" => body },
    });
    set_catalog(
        doc,
        catalog,
        "Names",
        dictionary! {
            "EmbeddedFiles" => dictionary! {
                "Names" => vec![
                    Object::string_literal("made-up-attachment.txt"),
                    Object::Reference(filespec),
                ],
            },
        },
    );
}

fn add_note(doc: &mut Document, page: ObjectId) {
    let note = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Text",
        "Rect" => vec![72.into(), 540.into(), 96.into(), 564.into()],
        "Contents" => Object::string_literal("MADE-UP-NOTE-CONTENTS"),
        "T" => Object::string_literal("Made Up Author"),
    });
    add_annots(doc, page, vec![Object::Reference(note)]);
}

fn add_bookmark(doc: &mut Document, catalog: ObjectId, page: ObjectId) {
    let outlines_id = doc.new_object_id();
    let item = doc.add_object(dictionary! {
        "Title" => Object::string_literal("MADE-UP-BOOKMARK-TITLE"),
        "Parent" => Object::Reference(outlines_id),
        "Dest" => vec![Object::Reference(page), Object::Name(b"Fit".to_vec())],
    });
    doc.objects.insert(
        outlines_id,
        dictionary! {
            "Type" => "Outlines",
            "First" => Object::Reference(item),
            "Last" => Object::Reference(item),
            "Count" => 1,
        }
        .into(),
    );
    set_catalog(doc, catalog, "Outlines", Object::Reference(outlines_id));
}

fn add_jump_link(doc: &mut Document, page: ObjectId, action: bool) {
    let mut link = dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![72.into(), 500.into(), 220.into(), 515.into()],
    };
    if action {
        link.set(
            "A",
            dictionary! {
                "S" => "GoTo",
                "D" => vec![Object::Reference(page), Object::Name(b"Fit".to_vec())],
            },
        );
    } else {
        link.set(
            "Dest",
            vec![Object::Reference(page), Object::Name(b"Fit".to_vec())],
        );
    }
    let link_id = doc.add_object(link);
    add_annots(doc, page, vec![Object::Reference(link_id)]);
}

fn add_web_link(doc: &mut Document, page: ObjectId) {
    let link = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![72.into(), 500.into(), 220.into(), 515.into()],
        "A" => dictionary! {
            "S" => "URI",
            "URI" => Object::string_literal("https://example.invalid/made-up-loss-link"),
        },
    });
    add_annots(doc, page, vec![Object::Reference(link)]);
}

fn add_tags(doc: &mut Document, catalog: ObjectId, page: ObjectId) {
    let root_id = doc.new_object_id();
    let elem = doc.add_object(dictionary! {
        "Type" => "StructElem",
        "S" => "P",
        "P" => Object::Reference(root_id),
        "Pg" => Object::Reference(page),
        "K" => 0,
    });
    doc.objects.insert(
        root_id,
        dictionary! {
            "Type" => "StructTreeRoot",
            "K" => vec![Object::Reference(elem)],
        }
        .into(),
    );
    set_catalog(doc, catalog, "MarkInfo", dictionary! { "Marked" => true });
    set_catalog(doc, catalog, "StructTreeRoot", Object::Reference(root_id));
}

fn encrypt(doc: &mut Document, user_password: &str) {
    doc.trailer.set(
        "ID",
        Object::Array(vec![
            Object::string_literal("0123456789abcdef"),
            Object::string_literal("0123456789abcdef"),
        ]),
    );
    let state = {
        let version = EncryptionVersion::V2 {
            document: doc,
            owner_password: "made-up-owner",
            user_password,
            key_length: 128,
            permissions: Permissions::all(),
        };
        EncryptionState::try_from(version).expect("encryption state")
    };
    doc.encrypt(&state).expect("made-up document encrypts");
}

fn saved(base: Base) -> Vec<u8> {
    let mut doc = base.doc;
    save(&mut doc)
}

fn losses(bytes: &[u8]) -> Vec<PdfLoss> {
    pdf_losses(&PdfSource::new(bytes)).expect("losses are readable")
}

#[test]
fn names_match_the_screens_contract_in_order() {
    let expected = [
        "signature",
        "filledFields",
        "formFields",
        "attachments",
        "notes",
        "bookmarks",
        "jumpLinks",
        "tags",
        "password",
    ];
    assert_eq!(PdfLoss::ALL.len(), expected.len());
    for (loss, name) in PdfLoss::ALL.into_iter().zip(expected) {
        assert_eq!(loss.as_str(), name);
        assert_eq!(
            serde_json::to_string(&loss).expect("serializes"),
            format!("\"{name}\"")
        );
    }
}

#[test]
fn a_plain_document_has_none_and_unreferenced_objects_do_not_count() {
    let base = base_doc(2);
    assert_eq!(losses(&saved(base)), []);

    // Unreferenced leftovers from older revisions are not part of the paper.
    let mut base = base_doc(2);
    let orphan_sig = base.doc.add_object(dictionary! {
        "Type" => "Sig",
        "ByteRange" => vec![0.into(), 1.into(), 2.into(), 0.into()],
    });
    let _ = orphan_sig;
    let _ = base.doc.add_object(lopdf::Stream::new(
        dictionary! { "Type" => "EmbeddedFile" },
        b"MADE-UP-ORPHAN-ATTACHMENT".to_vec(),
    ));
    let _ = base.doc.add_object(dictionary! {
        "Type" => "Outlines",
        "First" => Object::Null,
    });
    assert_eq!(losses(&saved(base)), []);
}

#[test]
fn each_loss_is_reported_only_when_the_paper_really_has_it() {
    // Signature (a signature field also belongs to the form).
    let mut base = base_doc(2);
    let page = base.pages[0];
    add_signature(&mut base.doc, base.catalog, page);
    assert_eq!(
        losses(&saved(base)),
        vec![PdfLoss::Signature, PdfLoss::FormFields]
    );

    // A filled text field loses both its answer and its fill-in capability.
    let mut base = base_doc(2);
    let page = base.pages[0];
    add_text_field(
        &mut base.doc,
        base.catalog,
        page,
        Some(Object::string_literal("MADE-UP-TYPED-ANSWER")),
    );
    assert_eq!(
        losses(&saved(base)),
        vec![PdfLoss::FilledFields, PdfLoss::FormFields]
    );

    // An empty text field is a form field without a filled answer.
    for empty in [
        None,
        Some(Object::string_literal("")),
        Some(Object::Name(b"Off".to_vec())),
    ] {
        let mut base = base_doc(2);
        let page = base.pages[0];
        add_text_field(&mut base.doc, base.catalog, page, empty);
        assert_eq!(losses(&saved(base)), vec![PdfLoss::FormFields]);
    }

    // A value and type inherited from the parent field still count.
    let mut base = base_doc(2);
    let page = base.pages[0];
    add_inherited_field(&mut base.doc, base.catalog, page);
    assert_eq!(
        losses(&saved(base)),
        vec![PdfLoss::FilledFields, PdfLoss::FormFields]
    );

    // Attachment by name tree.
    let mut base = base_doc(2);
    add_attachment(&mut base.doc, base.catalog);
    assert_eq!(losses(&saved(base)), vec![PdfLoss::Attachments]);

    // Attachment annotation without an embedded file still names an attachment.
    let mut base = base_doc(2);
    let annot = base.doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "FileAttachment",
        "Rect" => vec![72.into(), 600.into(), 96.into(), 624.into()],
        "Contents" => Object::string_literal("made-up-paperclip.txt"),
    });
    let page = base.pages[0];
    add_annots(&mut base.doc, page, vec![Object::Reference(annot)]);
    assert_eq!(losses(&saved(base)), vec![PdfLoss::Attachments]);

    // Sticky note.
    let mut base = base_doc(2);
    let page = base.pages[0];
    add_note(&mut base.doc, page);
    assert_eq!(losses(&saved(base)), vec![PdfLoss::Notes]);

    // Bookmark.
    let mut base = base_doc(2);
    let page = base.pages[0];
    add_bookmark(&mut base.doc, base.catalog, page);
    assert_eq!(losses(&saved(base)), vec![PdfLoss::Bookmarks]);

    // Jump links by destination and by GoTo action; a web link is not a loss.
    for action in [false, true] {
        let mut base = base_doc(2);
        let page = base.pages[0];
        add_jump_link(&mut base.doc, page, action);
        assert_eq!(losses(&saved(base)), vec![PdfLoss::JumpLinks]);
    }
    let mut base = base_doc(2);
    let page = base.pages[0];
    add_web_link(&mut base.doc, page);
    assert_eq!(losses(&saved(base)), []);

    // Tags.
    let mut base = base_doc(2);
    let page = base.pages[0];
    add_tags(&mut base.doc, base.catalog, page);
    assert_eq!(losses(&saved(base)), vec![PdfLoss::Tags]);

    // Password only, on an encrypted paper with an empty user password.
    let mut base = base_doc(2);
    encrypt(&mut base.doc, "");
    let mut doc = base.doc;
    assert_eq!(losses(&save_classic(&mut doc)), vec![PdfLoss::Password]);
}

#[test]
fn all_losses_and_no_others_are_reported_for_each_source() {
    let mut base = base_doc(2);
    let page = base.pages[0];
    add_signature(&mut base.doc, base.catalog, page);
    add_text_field(
        &mut base.doc,
        base.catalog,
        page,
        Some(Object::string_literal("MADE-UP-TYPED-ANSWER")),
    );
    add_attachment(&mut base.doc, base.catalog);
    add_note(&mut base.doc, page);
    add_bookmark(&mut base.doc, base.catalog, page);
    add_jump_link(&mut base.doc, page, true);
    add_tags(&mut base.doc, base.catalog, page);
    encrypt(&mut base.doc, "");
    let mut all_doc = base.doc;
    let all = save_classic(&mut all_doc);
    assert_eq!(losses(&all), PdfLoss::ALL.to_vec());

    let mut note_base = base_doc(2);
    let note_page = note_base.pages[0];
    add_note(&mut note_base.doc, note_page);
    let note_source = saved(note_base);

    let mut plan_base = base_doc(2);
    let plan_page = plan_base.pages[0];
    add_bookmark(&mut plan_base.doc, plan_base.catalog, plan_page);
    add_jump_link(&mut plan_base.doc, plan_page, false);
    let plan_source = saved(plan_base);

    let plain = saved(base_doc(2));
    let sources = [
        PdfSource::new(&plain),
        PdfSource::new(&note_source),
        PdfSource::new(&plan_source),
    ];
    let output = clean_pdf_join(
        &sources,
        &[
            JoinPage::new(0, 0),
            JoinPage::new(1, 0),
            JoinPage::new(2, 0),
        ],
    )
    .expect("sources without refused structures join");
    assert_eq!(
        output.source_losses,
        vec![
            vec![],
            vec![PdfLoss::Notes],
            vec![PdfLoss::Bookmarks, PdfLoss::JumpLinks],
        ]
    );
}

#[test]
fn a_locked_paper_without_its_password_cannot_be_inspected_yet() {
    let mut base = base_doc(2);
    encrypt(&mut base.doc, "made-up-user-password");
    let mut doc = base.doc;
    let locked = save_classic(&mut doc);
    let refusal = pdf_losses(&PdfSource::new(&locked)).expect_err("locked paper needs a password");
    assert_eq!(refusal.code, CleanRefusalCode::EncryptedSource);
}
