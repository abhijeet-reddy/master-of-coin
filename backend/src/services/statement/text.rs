//! PDF to lines of text in reading order.
//!
//! A PDF holds glyphs at positions, in any order. Glyphs on about the same baseline become
//! one line, from left to right, with a space where there is a gap. A table row therefore
//! reads as one line, which is what the layout readers match on.

use hayro_interpret::font::{Glyph, GlyphRun};
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro_interpret::kurbo::{BezPath, Rect};
use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, RenderContent, SoftMask, TransformExt, interpret_page,
};

use super::StatementError;

/// Card statements run to a handful of pages, or about twenty with the terms.
pub const MAX_PAGES: usize = 60;
/// More text than any statement has. Glyphs past it are ignored.
const MAX_GLYPHS: usize = 500_000;
/// Baselines this close (in points) are one line.
const LINE_TOLERANCE: f64 = 3.0;
/// A gap wider than this share of the font size is a space.
const SPACE_GAP: f64 = 0.25;
/// Stands for a glyph with no known character, such as a bank's own rupee sign.
pub const UNKNOWN: char = '\u{FFFD}';

/// A line, single-spaced, and where it stands on its page.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    /// Points from the top of the page.
    pub baseline: f64,
    /// Of its largest letters, in points.
    pub size: f64,
}

/// The text of a document: pages of lines, without empty ones.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Text {
    pub pages: Vec<Vec<Line>>,
}

impl Text {
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.pages.iter().flatten().map(|l| l.text.as_str())
    }

    /// Every line, each ended by a line break.
    pub fn joined(&self) -> String {
        self.lines().flat_map(|l| [l, "\n"]).collect()
    }
}

pub fn extract(pdf: Vec<u8>, password: Option<&str>) -> Result<Text, StatementError> {
    let pdf = Pdf::new_with_password(pdf, password.unwrap_or_default()).map_err(|e| match e {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) if password.is_some() => {
            StatementError::WrongPassword
        }
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => StatementError::Locked,
        LoadPdfError::Decryption(_) | LoadPdfError::Invalid => StatementError::Damaged,
    })?;
    let found = pdf.pages().len();
    if found == 0 {
        return Err(StatementError::Damaged);
    }
    if found > MAX_PAGES {
        return Err(StatementError::TooManyPages {
            found,
            max: MAX_PAGES,
        });
    }

    let cache = InterpreterCache::new();
    let mut left = MAX_GLYPHS;
    let mut pages = Vec::with_capacity(found);
    for page in pdf.pages().iter() {
        let (width, height) = page.render_dimensions();
        let mut context = Context::new(
            page.initial_transform(true).to_kurbo(),
            Rect::new(0.0, 0.0, width.into(), height.into()),
            &cache,
            pdf.xref(),
            InterpreterSettings {
                render_content: RenderContent::PAGE,
                ..Default::default()
            },
        );
        let mut glyphs = Glyphs {
            left,
            placed: Vec::new(),
        };
        interpret_page(page, &mut context, &mut glyphs);
        left = glyphs.left;
        pages.push(lines(glyphs.placed));
    }
    if pages.iter().all(Vec::is_empty) {
        return Err(StatementError::NoText);
    }
    Ok(Text { pages })
}

/// A glyph on the page, with the origin at the top left.
struct Placed {
    x: f64,
    end: f64,
    baseline: f64,
    size: f64,
    text: BfString,
}

/// Collects glyphs. Everything else on the page is ignored, so images are never decoded.
struct Glyphs {
    left: usize,
    placed: Vec<Placed>,
}

impl<'a> Device<'a> for Glyphs {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for glyph in run.glyphs() {
            if self.left == 0 {
                return;
            }
            self.left -= 1;
            let [a, b, c, d, x, baseline] = (props.transform * glyph.transform()).as_coeffs();
            // Sideways text (a form number along the margin) would cut through the lines.
            let upright = a > 0.0 && b.abs() < a * 0.1;
            if !upright || !x.is_finite() || !baseline.is_finite() {
                continue;
            }
            let advance = match &**glyph {
                Glyph::Outline(g) => g.advance_width(),
                Glyph::Type3(g) => g.advance_width(),
            };
            self.placed.push(Placed {
                x,
                end: x + a * f64::from(advance.unwrap_or(500.0)),
                baseline,
                size: c.hypot(d) * 1000.0,
                text: glyph.as_unicode().unwrap_or(BfString::Char(UNKNOWN)),
            });
        }
    }

    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

fn lines(mut glyphs: Vec<Placed>) -> Vec<Line> {
    glyphs.sort_by(|a, b| a.baseline.total_cmp(&b.baseline));
    glyphs
        .chunk_by_mut(|a, b| b.baseline - a.baseline <= LINE_TOLERANCE)
        .map(line)
        .filter(|l| !l.text.is_empty())
        .collect()
}

fn line(glyphs: &mut [Placed]) -> Line {
    let baseline = glyphs.first().map_or(0.0, |g| g.baseline);
    let size = glyphs.iter().map(|g| g.size).fold(0.0, f64::max);
    glyphs.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut out = String::new();
    let mut end = f64::NEG_INFINITY;
    for g in glyphs {
        if g.x - end > g.size * SPACE_GAP {
            out.push(' ');
        }
        end = end.max(g.end);
        match &g.text {
            BfString::Char(c) => out.push(*c),
            BfString::String(s) => out.push_str(s),
        }
    }
    let clean: String = out
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    Line {
        text: clean.split_whitespace().collect::<Vec<_>>().join(" "),
        baseline,
        size,
    }
}
