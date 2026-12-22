// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What a Markdown source may cost. The HTML parser behind the sanitiser opens a formatting element again in every
//! block after it, walks its whole stack of open elements for a tag, and compares each attribute of a tag with the
//! ones before it, so a small source could ask for millions of elements or minutes of work. Every source here answers
//! in time and with an answer that grows with it, and an ordinary document with HTML in it is still shown as HTML.

use std::time::Duration;

use holzwave_core::preview::render_markdown;

/// The answer for `source`, which must arrive within 20 seconds.
fn answer(id: &'static str, source: String) -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name(format!("render-{id}"))
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let _ = tx.send(render_markdown(&source));
        })
        .expect("spawn");
    rx.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|e| panic!("{id}: no answer within 20 seconds ({e})"))
}

/// The answer is at most 16 times the source, and never more than 16 MiB.
fn bounded(id: &'static str, source: String) {
    let most = (source.len() * 16).clamp(1024, 16 << 20);
    if let Some(out) = answer(id, source) {
        assert!(out.len() <= most, "{id}: the answer has {} bytes, the most is {most}", out.len());
    }
}

#[test]
fn unclosed_formatting_elements_are_not_opened_again_in_every_block() {
    let open: String = (0..1000).map(|i| format!("<em x{i}=1>")).collect();
    bounded("formatting", format!("<p>{open}</p>{}\n", "<div>a</div>".repeat(1000)));
    bounded("formatting-inline", format!("a {open}\n\n{}", "b\n\n".repeat(2000)));
}

#[test]
fn deep_nesting_answers_in_time() {
    bounded("quotes", format!("{}x\n", ">".repeat(60_000)));
    bounded("lists", format!("{}x\n", "- ".repeat(30_000)));
    bounded("divs", format!("{}x\n", "<div>".repeat(100_000)));
}

#[test]
fn a_tag_with_very_many_attributes_answers_in_time() {
    let mut source = String::from("<div");
    for i in 0..150_000 {
        source.push_str(&format!(" a{i}"));
    }
    source.push_str(">x</div>\n");
    bounded("attributes", source);
}

#[test]
fn an_ordinary_document_with_html_in_it_is_still_shown_as_html() {
    let badges = "<p align=\"center\">\n  <a href=\"https://example.org/a\"><img src=\"a.png\"></a>\n  <strong>bold</strong> <code>x</code>\n</p>\n\n";
    let body = "## Part\n\nText with *emphasis*, <sup>up</sup> and a [link](https://example.org/).\n\n- one\n- two\n\n";
    let html = render_markdown(&format!("{badges}{}", body.repeat(200))).expect("an ordinary document");
    assert!(html.contains("<strong>bold</strong>"), "the HTML of the document is kept");
    assert!(html.contains("<sup>up</sup>"));
    assert!(!html.contains("&lt;"), "no tag is shown as text");
    let quoted = render_markdown(&format!("{}deep\n", "> ".repeat(20))).expect("twenty quotes");
    assert_eq!(quoted.matches("<blockquote>").count(), 20);
}

#[test]
fn html_that_would_cost_too_much_is_shown_as_text() {
    let open: String = (0..1000).map(|i| format!("<em x{i}=1>")).collect();
    let html = render_markdown(&format!("# Title\n\n<p>{open}</p>{}\n", "<div>a</div>".repeat(1000))).expect("still a document");
    assert!(html.contains("<h1>Title</h1>"), "the Markdown of the document is kept");
    assert!(html.contains("&lt;em x0=1&gt;"), "its HTML is shown as text");
}
