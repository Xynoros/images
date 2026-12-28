//! The file a PDF is held in, which a program is handed and nothing else has.

use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use xynolog_pdf_text::pdf_file::{ArrivingPdf, PdfFile};

#[tokio::test]
async fn a_pdf_is_whole_in_a_file_that_has_no_name_and_that_its_user_alone_may_read() {
    let mut arriving = ArrivingPdf::begun().await.expect("a file is made");
    for some in [&b"%PDF "[..], b"", b"in three"] {
        arriving.add(some).await.expect("a piece is written");
    }
    assert_eq!(arriving.length(), 13);
    let pdf = arriving.whole().await.expect("the last piece is written");
    assert_eq!(pdf.length(), 13);

    let mut file = pdf.handed_over().expect("the file is handed over");
    let described = file.metadata().expect("the file is there");
    assert_eq!((described.nlink(), described.len()), (0, 13));
    assert_eq!(described.permissions().mode() & 0o777, 0o400);
    let mut read = Vec::new();
    file.read_to_end(&mut read).expect("the file reads");
    assert_eq!(read, b"%PDF in three");
}

#[tokio::test]
async fn whoever_is_handed_a_pdf_cannot_write_to_it() {
    let pdf = PdfFile::of(b"%PDF").await.expect("the PDF is written");
    let mut file = pdf.handed_over().expect("the file is handed over");
    file.write_all(b"other")
        .expect_err("it is open to be read alone");
}
