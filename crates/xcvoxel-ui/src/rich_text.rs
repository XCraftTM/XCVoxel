//! Formatted text of somebody else: descriptions and changelogs in Markdown or HTML.
//!
//! The text view knows neither folded parts nor videos, and centers text only when a single
//! `div` does it. So the text is split at the first two, and the rest is written the way the view
//! understands it.

use std::sync::{Arc, LazyLock};

use gpui_kit::assets::IconName;
use gpui_kit::base::{TextView, TextViewStyle};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, FontWeight, HighlightStyle, ImageCacheError, ImageSource, SharedString,
    StyleRefinement, Window, div, px, rems,
};
use regex::{Captures, Regex};
use xcvoxel_store::{FormattedText, StoreProvider};

use crate::components::{cover, pressable, u};
use crate::main_window::open_link;
use crate::theme_bridge::XcPalette;
use crate::web_image::web_image;

/// Elements of HTML. Everything else is a placeholder such as `/give <player>`.
const ELEMENTS: &str = " a abbr article aside b big blockquote body br caption cite code col \
    colgroup dd del dfn div dl dt em figcaption figure font footer h1 h2 h3 h4 h5 h6 head header \
    hr html i ins kbd li main mark nav ol p picture pre q s samp section small source span strike \
    strong style script sub sup table tbody td tfoot th thead title tr tt u ul var wbr ";

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

static TAG: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"(?s)<!--.*?-->|<(/?)([a-zA-Z][a-zA-Z0-9-]*)((?:[^<>"']|"[^"]*"|'[^']*')*)>"#)
});
static ALIGN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"(?i)(?:\balign\s*=\s*["']?|text-align\s*:\s*)(center|right|left)"#)
});
static VIDEO: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"//www\.youtube(?:-nocookie)?\.com/embed/([\w-]{11})\b"));

/// Formatted text, read once and cheap to draw again.
#[derive(Debug, Clone, PartialEq)]
pub struct RichText(Arc<[Block]>);

#[derive(Debug, Clone, PartialEq)]
enum Block {
    /// HTML the text view can show.
    Text(SharedString),
    /// Part that opens with a click on its title.
    Fold(SharedString, Vec<Block>),
    /// A video on YouTube, and whether it stands in the middle.
    Video(SharedString, bool),
}

impl RichText {
    pub fn read(text: &FormattedText) -> Self {
        match text {
            FormattedText::Markdown(text) => Self::markdown(text),
            FormattedText::Html(html) => Self::html(html),
        }
    }

    pub fn markdown(text: &str) -> Self {
        let options = markdown::Options {
            parse: markdown::ParseOptions::gfm(),
            compile: markdown::CompileOptions {
                allow_dangerous_html: true,
                allow_any_img_src: true,
                ..Default::default()
            },
        };
        // Only MDX has syntax errors.
        Self::html(&markdown::to_html_with_options(text, &options).unwrap_or_default())
    }

    fn html(html: &str) -> Self {
        let mut reader = Reader::default();
        let mut end = 0;
        for tag in TAG.captures_iter(html) {
            let whole = tag.get_match();
            reader.html.push_str(&html[end..whole.start()]);
            reader.tag(&tag);
            end = whole.end();
        }
        reader.html.push_str(&html[end..]);
        while !reader.folds.is_empty() {
            reader.end_fold();
        }
        reader.end_text();
        Self(reader.blocks.into())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Default)]
struct Reader {
    blocks: Vec<Block>,
    html: String,
    /// Start tags of the `div`s around this place. They go on after a fold or video.
    divs: Vec<String>,
    /// Lists, tables and quotes around this place. They cannot be split.
    nested: usize,
    /// Titles of the folds around this place, with the blocks before them.
    folds: Vec<(String, Vec<Block>)>,
}

impl Reader {
    fn tag(&mut self, tag: &Captures) {
        let Some(name) = tag.get(2) else {
            return; // A comment.
        };
        let (name, attributes) = (name.as_str().to_ascii_lowercase(), &tag[3]);
        let closes = &tag[1] == "/";
        let align = ALIGN.captures(attributes).map(|found| found[1].to_ascii_lowercase());
        let align = if name == "center" { Some("center".to_string()) } else { align };
        match name.as_str() {
            "div" | "center" if closes => {
                self.divs.pop();
                self.html.push_str("</div>");
            }
            "div" | "center" => {
                let start =
                    align.map_or("<div>".into(), |align| format!("<div align=\"{align}\">"));
                self.html.push_str(&start);
                self.divs.push(start);
            }
            "details" if self.nested > 0 => {}
            "details" if closes => self.end_fold(),
            "details" => {
                self.end_text();
                self.folds.push((String::new(), std::mem::take(&mut self.blocks)));
            }
            "summary" if self.nested > 0 || self.folds.is_empty() => {
                self.html.push_str(if closes { "</b></p>" } else { "<p><b>" });
            }
            "summary" if closes => {
                let title = plain(&std::mem::take(&mut self.html));
                if let Some(fold) = self.folds.last_mut() {
                    fold.0 = title;
                }
                self.html = self.divs.concat();
            }
            "summary" => self.end_text(),
            "iframe" => {
                let video = VIDEO.captures(attributes).filter(|id| &id[1] != "videoseries");
                if let (Some(video), 0) = (video, self.nested) {
                    self.end_text();
                    let centered = self.divs.iter().any(|start| start.contains("center"));
                    self.blocks.push(Block::Video(video[1].to_string().into(), centered));
                }
            }
            "input" => {
                let checked = attributes.contains("checked=");
                self.html.push_str(if checked { "☑ " } else { "☐ " });
            }
            "img" if attributes.replace(' ', "").contains("margin-left:auto") => {
                self.html.push_str(&format!("<div align=\"center\">{}</div>", &tag[0]));
            }
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if align.is_some() => {
                let align = align.unwrap_or_default();
                self.html.push_str(&format!("<{name} align=\"{align}\">"));
            }
            // Outside of other elements, the view would give each picture a line of its own.
            "img" => self.html.push_str(&format!("<span>{}</span>", &tag[0])),
            name if ELEMENTS.contains(&format!(" {name} ")) => {
                match name {
                    "ul" | "ol" | "table" | "blockquote" if closes => {
                        self.nested = self.nested.saturating_sub(1);
                    }
                    "ul" | "ol" | "table" | "blockquote" => self.nested += 1,
                    // The view would drop an empty cell and move the ones behind it.
                    "td" | "th" if closes && self.html.ends_with('>') => {
                        self.html.push('\u{200B}');
                    }
                    _ => {}
                }
                self.html.push_str(&tag[0]);
            }
            _ => self.html.push_str(&tag[0].replace('<', "&lt;")),
        }
    }

    /// End the text here. The `div`s around it go on in the next one.
    fn end_text(&mut self) {
        let html = std::mem::replace(&mut self.html, self.divs.concat());
        let visible = html.contains("<img") || html.contains("<hr") || !plain(&html).is_empty();
        if visible {
            self.blocks.push(Block::Text(html.into()));
        }
    }

    fn end_fold(&mut self) {
        self.end_text();
        if let Some((title, before)) = self.folds.pop() {
            let body = std::mem::replace(&mut self.blocks, before);
            self.blocks.push(Block::Fold(title.into(), body));
        }
    }
}

/// Text without its tags.
fn plain(html: &str) -> String {
    let text = TAG.replace_all(html, "");
    let text = text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"");
    text.replace("&amp;", "&").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Element that draws a [`RichText`].
#[derive(IntoElement)]
pub struct RichTextView {
    id: &'static str,
    text: RichText,
    store: Option<Arc<dyn StoreProvider>>,
    p: XcPalette,
}

/// Show formatted text.
pub fn rich_text(id: &'static str, text: &RichText, p: XcPalette) -> RichTextView {
    RichTextView { id, text: text.clone(), store: None, p }
}

/// A picture in a text. Plugins only get those they are allowed to load.
fn picture(store: Option<&Arc<dyn StoreProvider>>, url: String, size: u32) -> ImageSource {
    if store.is_some_and(|store| !store.may_show(&url)) {
        let refused = ImageCacheError::Asset("the plugin may not use this server".into());
        return ImageSource::Custom(Arc::new(move |_, _| Some(Err(refused.clone()))));
    }
    web_image(url, size)
}

impl RenderOnce for RichTextView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let blocks = self.blocks(&self.text.0, "block", window, cx);
        let color = self.p.text_secondary;
        v_flex().id(self.id).w_full().min_w_0().gap(u(14.0)).text_color(color).children(blocks)
    }
}

impl RichTextView {
    /// The store the text comes from.
    pub fn of_store(self, store: Option<Arc<dyn StoreProvider>>) -> Self {
        Self { store, ..self }
    }

    fn blocks(
        &self,
        blocks: &[Block],
        path: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let draw = |(ix, block): (usize, &Block)| {
            let id = SharedString::from(format!("{path}-{ix}"));
            match block {
                Block::Text(html) => {
                    let store = self.store.clone();
                    TextView::html(id, html.clone())
                        .style(text_style(self.p))
                        .image_source(move |url| picture(store.as_ref(), url.to_string(), 1200))
                        .on_link_click(|address, _, window, cx| open_link(address, window, cx))
                        .selectable(true)
                        .into_any_element()
                }
                Block::Fold(title, body) => self.fold(id, title, body, window, cx),
                Block::Video(video, centered) => self.video(id, video, *centered),
            }
        };
        blocks.iter().enumerate().map(draw).collect()
    }

    fn fold(
        &self,
        id: SharedString,
        title: &SharedString,
        body: &[Block],
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let p = self.p;
        let state = window.use_keyed_state(id.clone(), cx, |_, _| false);
        let is_open = *state.read(cx);
        let arrow = if is_open { IconName::ChevronDown } else { IconName::ChevronRight };
        let title = if title.is_empty() { "…".into() } else { title.clone() };
        let body = is_open.then(|| {
            let blocks = self.blocks(body, &id, window, cx);
            v_flex().px(u(16.0)).pt(u(6.0)).pb(u(16.0)).gap(u(12.0)).children(blocks)
        });
        let head = pressable(SharedString::from(format!("{id}-title")), title.clone(), p)
            .aria_expanded(is_open)
            .flex()
            .items_center()
            .gap(u(10.0))
            .px(u(12.0))
            .py(u(9.0))
            .rounded(p.radius_md)
            .font_weight(FontWeight::MEDIUM)
            .hover(move |s| s.bg(p.bg_elevated))
            .child(Icon::new(arrow).flex_none().size(u(16.0)).text_color(p.text_muted))
            .child(div().flex_1().min_w_0().child(title))
            .on_click(move |_, _, cx| {
                state.update(cx, |is_open, cx| {
                    *is_open = !*is_open;
                    cx.notify();
                });
            });
        v_flex()
            .w_full()
            .rounded(p.radius_md)
            .bg(p.bg_surface)
            .overflow_hidden()
            .child(head)
            .children(body)
            .into_any_element()
    }

    fn video(&self, id: SharedString, video: &str, centered: bool) -> AnyElement {
        let p = self.p;
        let address = format!("https://www.youtube.com/watch?v={video}");
        let still = format!("https://i.ytimg.com/vi/{video}/hqdefault.jpg");
        let still = picture(self.store.as_ref(), still, 960);
        let play = div()
            .p(u(16.0))
            .rounded_full()
            .bg(p.bg_void.alpha(0.78))
            .child(Icon::new(IconName::Play).size(u(24.0)));
        let video = pressable(id, address.clone(), p)
            .relative()
            .w_full()
            .max_w(u(520.0))
            .aspect_ratio(16.0 / 9.0)
            .rounded(p.radius_md)
            .overflow_hidden()
            .bg(p.bg_surface)
            .hover(move |s| s.border_color(p.border_strong))
            .child(cover(still, p.radius_md))
            .child(h_flex().absolute().inset_0().justify_center().child(play))
            .on_click(move |_, window, cx| open_link(&address, window, cx));
        h_flex().w_full().when(centered, |row| row.justify_center()).child(video).into_any_element()
    }
}

fn text_style(p: XcPalette) -> TextViewStyle {
    TextViewStyle::default()
        .with_dark(true)
        .with_foreground(p.text_secondary)
        .with_muted_foreground(p.text_muted)
        .with_strong(HighlightStyle { color: Some(p.text_primary), ..Default::default() })
        .with_link(p.accent_aqua)
        .with_link_hover(p.accent_aqua_hover)
        .with_selection(p.accent_aqua.alpha(0.28))
        .with_code_background(p.bg_elevated)
        .with_border(p.border_default)
        .with_table_head(StyleRefinement::default().bg(p.bg_elevated))
        .with_inline_code(HighlightStyle {
            background_color: Some(p.bg_elevated),
            ..Default::default()
        })
        .with_heading(move |level| {
            let size = [1.75, 1.4, 1.17, 1.0].get(usize::from(level) - 1).unwrap_or(&0.92);
            let heading =
                StyleRefinement::default().text_size(rems(*size)).text_color(p.text_primary);
            // As on the pages of the stores, a line closes the two largest ones.
            if level > 2 {
                return heading;
            }
            heading.border_b(px(1.0)).border_color(p.border_default).pb(rems(0.35)).mb(rems(0.8))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(text: RichText) -> String {
        let [Block::Text(html)] = &*text.0 else { panic!("more than one text: {text:?}") };
        html.to_string()
    }

    #[test]
    fn centering_ends_where_its_tags_close() {
        // The head of many descriptions, with both tags in one line.
        let html = only(RichText::markdown(
            "<div align=\"center\"><center>\n\n# Zoomify\n\n</center></div>\n\n## Use\n\n- One\n",
        ));
        let (head, rest) = html.split_once("<h2>").expect("second heading");
        assert_eq!(head.matches("<div align=\"center\">").count(), 2, "{head}");
        assert_eq!(head.matches("</div>").count(), 2, "{head}");
        assert!(head.contains("<h1>Zoomify</h1>") && !rest.contains("div"), "{html}");
    }

    #[test]
    fn alignment_comes_from_attributes_and_styles() {
        let html = |text| only(RichText::html(text));
        assert_eq!(html("<p align=center>a</p>"), "<p align=\"center\">a</p>");
        assert_eq!(html("<p style='text-align: Center;'>a</p>"), "<p align=\"center\">a</p>");
        let image = "<img src=\"x\" style=\"display: block; margin-left: auto\">";
        assert_eq!(html(image), format!("<div align=\"center\">{image}</div>"));
    }

    #[test]
    fn folds_and_videos_are_blocks_of_their_own() {
        let text = RichText::markdown(
            "<center>\n\nBefore\n\n<details>\n<summary><b>More</b>\n &amp; info</summary>\n\n* `one`\n\n</details>\n\n<iframe src=\"https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ?rel=0\"></iframe>\n\nAfter\n\n</center>",
        );
        let [Block::Text(before), Block::Fold(title, body), video, Block::Text(after)] = &*text.0
        else {
            panic!("wrong blocks: {text:?}");
        };
        assert!(before.contains("<p>Before</p>"), "{before}");
        assert_eq!(title, "More & info");
        assert!(matches!(&body[..], [Block::Text(html)] if html.contains("<code>one</code>")));
        assert_eq!(video, &Block::Video("dQw4w9WgXcQ".into(), true));
        assert!(after.starts_with("<div align=\"center\">") && after.contains("After"), "{after}");
    }

    #[test]
    fn lists_and_tables_stay_in_one_piece() {
        let html = only(RichText::markdown(
            "- a\n  <details><summary>S</summary>inner</details>\n- [x] b\n\n| a | b |\n|---|---|\n|  | c |\n",
        ));
        assert!(html.contains("<p><b>S</b></p>inner"), "{html}");
        assert!(html.contains("☑ ") && html.contains("<td>\u{200B}</td>"), "{html}");
    }

    #[test]
    fn code_and_placeholders_stay_as_written() {
        let html = only(RichText::markdown(
            "`/give <player>` or /give <player> now.\n\n```\n<center>\n```\n<!-- hidden -->\n",
        ));
        assert!(
            html.contains("<code>/give &lt;player&gt;</code> or /give &lt;player> now."),
            "{html}"
        );
        assert!(html.contains("&lt;center&gt;") && !html.contains("hidden"), "{html}");
    }
}
