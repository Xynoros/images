//! A text as it is kept: the file that is added to its resource.

use xynolog::types::{
    ExtractedText, ExtractionDeclined, ExtractionOutcome, PageAnchoredText,
    PageAnchoredTextDeclined, PageAnchoredTextExtracted, PageAnchoredTextExtractedLinesItem,
    PdfTextItem,
};

/// `outcome` as the file that holds it, which the SDK's
/// `anchored_text::unpack_anchored_text` reads back. Each member of the one is
/// named where the other is made of it, so a member added to either fails to
/// compile here until it is carried.
pub fn packed(outcome: &ExtractionOutcome) -> PageAnchoredText {
    match outcome {
        ExtractionOutcome::ExtractedText(ExtractedText {
            text,
            items,
            kind: _,
            method,
            pdf_class,
            ocr_confidence,
            unread_pages,
        }) => PageAnchoredText::PageAnchoredTextExtracted(PageAnchoredTextExtracted {
            text: text.clone(),
            lines: lines_of(items),
            method: *method,
            pdf_class: *pdf_class,
            ocr_confidence: ocr_confidence.clone(),
            unread_pages: unread_pages.clone(),
        }),
        ExtractionOutcome::ExtractionDeclined(ExtractionDeclined { kind: _, declined }) => {
            PageAnchoredText::PageAnchoredTextDeclined(PageAnchoredTextDeclined {
                declined: *declined,
            })
        }
    }
}

/// The items as lines: each run of items that share a page, a y and a height
/// is one line, its words in the items' order. Only items that follow one
/// another are put together, and none is moved, so the items are read back as
/// they were given. A word keeps its own x and width.
fn lines_of(items: &[PdfTextItem]) -> Vec<PageAnchoredTextExtractedLinesItem> {
    let mut lines: Vec<PageAnchoredTextExtractedLinesItem> = Vec::new();
    for item in items {
        // Offsets are whole numbers of code points; a word holds them as numbers beside its place.
        let word = vec![item.x, item.width, item.start as f64, item.end as f64];
        match lines.last_mut() {
            Some(line) if (line.p, line.y, line.h) == (item.page, item.y, item.height) => {
                line.words.push(word);
            }
            _ => lines.push(PageAnchoredTextExtractedLinesItem {
                p: item.page,
                y: item.y,
                h: item.height,
                words: vec![word],
            }),
        }
    }
    lines
}
