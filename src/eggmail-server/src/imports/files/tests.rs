use super::*;

const MBOX: &[u8] = b"From lan@x Mon Mar  4 10:00:00 2019\nSubject: a\n\ntext\n";

fn part(file: &str, size: u64, offset: u64) -> FilePart {
    FilePart { file: file.to_owned(), folder: None, size, offset, content: Bytes::from_static(MBOX) }
}

fn upload(next_offset: u64) -> UploadProgress {
    UploadProgress {
        file: "all.mbox".to_owned(),
        folder: None,
        size: 1000,
        next_offset,
        is_mbox: true,
        is_inside_large_message: false,
    }
}

#[test]
fn a_part_continues_the_file_where_it_stopped() {
    let progress = ImportProgress { upload: Some(upload(600)), ..ImportProgress::default() };
    let wrong = |next_offset| Err(PartRefusal::WrongOffset { next_offset });
    for (part, expected) in [
        (part("all.mbox", 1000, 600), Ok(upload(600))),
        (part("all.mbox", 1000, 500), wrong(600)),
        (part("all.mbox", 1001, 600), wrong(0)),
        (part("other.mbox", 1000, 600), wrong(0)),
        (part("all.mbox", 1000, 0), Ok(upload(0))),
    ] {
        assert_eq!(upload_of(&progress, &part), expected, "{} {} {}", part.file, part.size, part.offset);
    }

    assert_eq!(upload_of(&ImportProgress::default(), &part("all.mbox", 1000, 600)), wrong(0));
}

#[test]
fn a_file_that_is_no_mail_is_refused() {
    for (content, expected) in [
        (&b"Subject: hello\r\n\r\ntext"[..], Ok(false)),
        (MBOX, Ok(true)),
        (b"PK\x03\x04 an archive", Err(PartRefusal::NoMail)),
        (b"!BDN an Outlook file", Err(PartRefusal::NoMail)),
        (b"just some text\n", Err(PartRefusal::NoMail)),
    ] {
        let part = FilePart { content: Bytes::from_static(content), ..part("file", 100, 0) };
        let is_mbox = upload_of(&ImportProgress::default(), &part).map(|upload| upload.is_mbox);
        assert_eq!(is_mbox, expected, "{}", String::from_utf8_lossy(content));
    }
}

#[test]
fn a_file_names_the_folder_of_its_mail() {
    for (file, expected) in [
        ("Work.mbox", "Work"),
        ("Takeout/Mail/Khách hàng.mbox", "Khách hàng"),
        ("C:\\mail\\2019.v2.mbox", "2019.v2"),
        ("Archive", "Archive"),
    ] {
        assert_eq!(name_without_ending(file), expected);
    }
}

#[test]
fn what_a_message_says_about_itself_decides_first() {
    let mbox = |folder: Option<&str>| UploadProgress { folder: folder.map(str::to_owned), ..upload(0) };
    let eml = UploadProgress { file: "hello.eml".to_owned(), is_mbox: false, ..upload(0) };
    let labeled = "X-Gmail-Labels: Sent\r\nSubject: a\r\n\r\ntext\r\n";
    let plain = "Subject: a\r\n\r\ntext\r\n";
    for (message, upload, expected) in [
        (labeled, mbox(Some("Work")), "role:sent"),
        (plain, mbox(Some("Work")), "folder:Work"),
        (plain, mbox(None), "folder:all"),
        (plain, eml, "folder:Imported"),
        (plain, mbox(Some("Trash")), "left out"),
        ("X-Mozilla-Status: 0009\r\nSubject: a\r\n\r\ntext\r\n", mbox(None), "left out"),
        ("no header at all", mbox(None), "unreadable"),
    ] {
        let found = match saved_in(&Bytes::copy_from_slice(message.as_bytes()), &upload, 1000) {
            Saved::Mail { target, .. } => target.into(),
            Saved::LeftOut => "left out".to_owned(),
            Saved::TooLarge => "too large".to_owned(),
            Saved::Unreadable => "unreadable".to_owned(),
        };
        assert_eq!(found, expected, "{message}");
    }

    assert!(matches!(saved_in(&Bytes::from(plain), &mbox(None), 10), Saved::TooLarge));
}
