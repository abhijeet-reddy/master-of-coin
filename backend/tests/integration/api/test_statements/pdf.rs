//! Made-up PDFs. Every name, number and amount in these tests is invented.

use lopdf::content::{Content, Operation};
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, CryptFilter};
use lopdf::{
    Dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream,
    StringFormat, dictionary,
};
use std::collections::BTreeMap;
use std::sync::Arc;

pub enum Lock {
    /// The older 128-bit RC4 that many banks still use.
    Rc4,
    Aes128,
}

/// A PDF with these pages. A line's cells are divided by `|` and stand apart on the page.
///
/// Cells are written column by column, so reading them in file order gives nonsense, as with
/// a real statement. A line that starts with `~` is only half a line below the one before.
pub fn pages(pages: &[&str]) -> Document {
    let mut doc = Document::with_version("1.5");
    let tree = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let kids: Vec<Object> = pages
        .iter()
        .map(|text| {
            let content = doc.add_object(Stream::new(dictionary! {}, written(text)));
            doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => tree, "Contents" => content,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
            })
            .into()
        })
        .collect();
    finish(doc, tree, kids)
}

fn written(text: &str) -> Vec<u8> {
    let mut down = 0;
    let mut cells: Vec<(usize, usize, &str)> = Vec::new();
    for line in text.trim_matches('\n').lines() {
        let half = line.strip_prefix('~');
        down += if half.is_some() { 6 } else { 12 };
        let columns = half.unwrap_or(line).split('|').enumerate();
        cells.extend(columns.map(|(column, cell)| (column, down, cell.trim())));
    }
    cells.sort_unstable();
    let mut operations = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 8.into()]),
    ];
    for (column, down, cell) in cells {
        // The first column holds whole sentences in the headings, so it is the widest.
        let x = if column == 0 { 30 } else { 250 + 80 * column };
        let place = [1, 0, 0, 1, x, 822 - down].map(|n| Object::from(n as i64));
        operations.push(Operation::new("Tm", place.to_vec()));
        let bytes = cell.replace('¦', "|").into_bytes();
        operations.push(Operation::new(
            "Tj",
            vec![Object::String(bytes, StringFormat::Literal)],
        ));
    }
    operations.push(Operation::new("ET", vec![]));
    Content { operations }.encode().unwrap()
}

fn finish(mut doc: Document, tree: lopdf::ObjectId, kids: Vec<Object>) -> Document {
    let count = kids.len() as i64;
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
    doc.trailer.set("Root", root);
    let id = Object::String(b"made-up-statement".to_vec(), StringFormat::Literal);
    doc.trailer.set("ID", vec![id.clone(), id]);
    doc
}

pub fn bytes(mut doc: Document) -> Vec<u8> {
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

pub fn locked(mut doc: Document, password: &str, lock: Lock) -> Vec<u8> {
    let permissions = Permissions::all();
    let state: EncryptionState = match lock {
        Lock::Rc4 => EncryptionVersion::V2 {
            document: &doc,
            owner_password: "the bank's own",
            user_password: password,
            key_length: 128,
            permissions,
        },
        Lock::Aes128 => {
            let filter: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
            EncryptionVersion::V4 {
                document: &doc,
                encrypt_metadata: true,
                crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]),
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: "the bank's own",
                user_password: password,
                permissions,
            }
        }
    }
    .try_into()
    .unwrap();
    doc.encrypt(&state).unwrap();
    bytes(doc)
}

/// A small file whose one page unpacks to `megabytes` of nothing.
pub fn bomb(megabytes: usize) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let tree = doc.new_object_id();
    let mut stream = Stream::new(dictionary! {}, vec![b' '; megabytes * 1024 * 1024]);
    stream.compress().unwrap();
    let content = doc.add_object(stream);
    let page = page_of(&mut doc, tree, content, Dictionary::new());
    bytes(finish(doc, tree, vec![page]))
}

/// A page that draws a form ten times, which draws a form ten times, and so on.
pub fn nested(levels: usize) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let tree = doc.new_object_id();
    let mut inner = doc.add_object(Stream::new(form(Dictionary::new()), b"q Q".to_vec()));
    for _ in 0..levels {
        let uses = dictionary! { "XObject" => dictionary! { "X" => inner } };
        inner = doc.add_object(Stream::new(form(uses), b"/X Do ".repeat(10)));
    }
    let content = doc.add_object(Stream::new(dictionary! {}, b"/X Do".to_vec()));
    let uses = dictionary! { "XObject" => dictionary! { "X" => inner } };
    let page = page_of(&mut doc, tree, content, uses);
    bytes(finish(doc, tree, vec![page]))
}

fn form(resources: Dictionary) -> Dictionary {
    dictionary! {
        "Type" => "XObject", "Subtype" => "Form", "Resources" => resources,
        "BBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
    }
}

fn page_of(
    doc: &mut Document,
    tree: lopdf::ObjectId,
    content: lopdf::ObjectId,
    resources: Dictionary,
) -> Object {
    doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => tree, "Contents" => content, "Resources" => resources,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
    })
    .into()
}
