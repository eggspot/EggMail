use std::io::Write as _;

use eggmail_mime::office_text::{OfficeTexts, is_office_file};
use flate2::Compression;
use flate2::write::DeflateEncoder;

const PLENTY: usize = 1024 * 1024;

struct Part {
    name: &'static str,
    content: Vec<u8>,
    is_deflated: bool,
}

fn part(name: &'static str, content: &str) -> Part {
    Part { name, content: content.as_bytes().to_vec(), is_deflated: true }
}

fn deflated(content: &[u8]) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(content).expect("the content is packed");
    encoder.finish().expect("the content is packed")
}

fn archive(parts: &[Part]) -> Vec<u8> {
    let (mut file, mut directory) = (Vec::new(), Vec::new());
    for Part { name, content, is_deflated } in parts {
        let offset = u32::try_from(file.len()).expect("a small file");
        let data = if *is_deflated { deflated(content) } else { content.clone() };
        let method = if *is_deflated { 8_u16 } else { 0 };
        let packed = u32::try_from(data.len()).expect("a small part");
        let whole = u32::try_from(content.len()).expect("a small part");
        let name_length = u16::try_from(name.len()).expect("a short name");
        file.extend(b"PK\x03\x04\x14\0\0\0");
        file.extend(method.to_le_bytes());
        file.extend([0; 8]);
        file.extend(packed.to_le_bytes());
        file.extend(whole.to_le_bytes());
        file.extend(name_length.to_le_bytes());
        file.extend([0; 2]);
        file.extend(name.as_bytes());
        file.extend(data);

        directory.extend(b"PK\x01\x02\x14\0\x14\0\0\0");
        directory.extend(method.to_le_bytes());
        directory.extend([0; 8]);
        directory.extend(packed.to_le_bytes());
        directory.extend(whole.to_le_bytes());
        directory.extend(name_length.to_le_bytes());
        directory.extend([0; 12]);
        directory.extend(offset.to_le_bytes());
        directory.extend(name.as_bytes());
    }

    let (start, length) = (file.len(), directory.len());
    let count = u16::try_from(parts.len()).expect("a few parts");
    file.extend(directory);
    file.extend(b"PK\x05\x06\0\0\0\0");
    file.extend(count.to_le_bytes());
    file.extend(count.to_le_bytes());
    file.extend(u32::try_from(length).expect("a small directory").to_le_bytes());
    file.extend(u32::try_from(start).expect("a small file").to_le_bytes());
    file.extend([0; 2]);
    file
}

fn words(text: &str) -> Vec<&str> {
    text.split_whitespace().collect()
}

#[test]
fn letters_tables_and_slides_give_their_words() {
    let letter = archive(&[
        part("[Content_Types].xml", "<Types>not this</Types>"),
        part("word/document.xml", "<w:p><w:t>B&#225;o gi&#xE1;</w:t></w:p><w:p><w:t>A &amp; B</w:t></w:p>"),
    ]);
    let table = archive(&[
        part("xl/sharedStrings.xml", "<sst><si><t>Boxes</t></si><si><t>Price</t></si></sst>"),
        part("xl/worksheets/sheet1.xml", "<row><c><v>42</v></c><c><v>7</v></c></row>"),
    ]);
    let slides = archive(&[part("ppt/slides/slide1.xml", "<a:p><a:t>Hello</a:t></a:p>")]);
    let open = Part { is_deflated: false, ..part("content.xml", "<text:p>Open</text:p><text:p>text</text:p>") };
    for (file, expected) in [
        (letter, &["Báo", "giá", "A", "&", "B"][..]),
        (table, &["Boxes", "Price", "42", "7"][..]),
        (slides, &["Hello"][..]),
        (archive(&[open]), &["Open", "text"][..]),
    ] {
        assert_eq!(words(&OfficeTexts::new(PLENTY).text_of(&file, PLENTY)), expected);
    }
}

#[test]
fn files_are_known_by_their_ending() {
    assert!(["Offer.DOCX", "a.xlsm", "b.odp"].into_iter().all(is_office_file));
    assert!(["offer.doc", "a.zip", "docx.txt", ""].into_iter().all(|name| !is_office_file(name)));
}

#[test]
fn all_files_of_a_message_share_what_may_be_unpacked() {
    let bomb = "<w:p></w:p>".repeat(16 * 1024);
    let parts: Vec<Part> = (0..10).map(|_| part("word/document.xml", &bomb)).collect();
    let file = archive(&parts);
    assert!(file.len() < bomb.len(), "{} bytes hold 10 parts of {}", file.len(), bomb.len());
    let after = archive(&[part("word/document.xml", "<w:t>after</w:t>")]);

    let mut patient = OfficeTexts::new(200 * bomb.len());
    patient.text_of(&file, PLENTY);
    assert_eq!(words(&patient.text_of(&after, PLENTY)), ["after"]);
    let mut careful = OfficeTexts::new(3 * bomb.len());
    careful.text_of(&file, PLENTY);
    assert_eq!(careful.text_of(&after, PLENTY), "", "nothing is left for the next file");
}

#[test]
fn the_text_ends_at_the_limit_and_broken_files_give_none() {
    let long = archive(&[part("word/document.xml", &"<w:t>word</w:t><w:p/>".repeat(1000))]);
    let text = OfficeTexts::new(PLENTY).text_of(&long, 100);
    assert!((100..200).contains(&text.len()), "{}", text.len());
    for length in 0..long.len() {
        OfficeTexts::new(PLENTY).text_of(&long[..length], PLENTY);
    }

    let mut wrong = long;
    let end = wrong.len() - 6;
    wrong[end..end + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(OfficeTexts::new(PLENTY).text_of(&wrong, PLENTY), "");
}
