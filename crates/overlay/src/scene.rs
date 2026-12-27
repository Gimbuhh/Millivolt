//! What the HUD draws and where, worked out before anything is painted.
//!
//! A [`Scene`] lists every text, bar, logo and graph with its exact place in DIPs. The renderer
//! paints it, the window is sized from it, and tests check that nothing in it is cut off or
//! overlaps, for any layout and any reading.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_METRICS,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    IDWriteTextLayout, IDWriteTypography,
};
use windows::core::PCWSTR;

use crate::format::BadgeTone;
use crate::renderer::{RenderError, create_text_format, resolve_ui_font_family};

/// Every text style of the HUD.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    /// The card's FPS number.
    Hero,
    /// The bar's FPS number.
    BarFps,
    /// A reading.
    Value,
    /// A reading that stands out: 1 % low, frame time, voltage.
    Strong,
    /// One step smaller than `Strong`, when a long state like `SAFE MODE` shares the memory row.
    StrongSmall,
    /// A quieter reading: clock and fan speed.
    Quiet,
    /// A name such as `GPU` or `VRAM`.
    Label,
    /// A hardware name.
    Name,
    /// The same roles in the bar, one step smaller: its single line is short of width.
    BarValue,
    BarStrong,
    BarQuiet,
    BarLabel,
}

impl Font {
    const ALL: [Self; 12] = [
        Self::Hero,
        Self::BarFps,
        Self::Value,
        Self::Strong,
        Self::StrongSmall,
        Self::Quiet,
        Self::Label,
        Self::Name,
        Self::BarValue,
        Self::BarStrong,
        Self::BarQuiet,
        Self::BarLabel,
    ];

    pub fn size(self) -> f32 {
        match self {
            Self::Hero => 23.0,
            Self::BarFps => 15.0,
            Self::Value | Self::Strong | Self::BarValue | Self::BarStrong => 12.5,
            Self::StrongSmall | Self::Quiet | Self::Label | Self::Name => 11.5,
            Self::BarQuiet | Self::BarLabel => 11.0,
        }
    }

    /// Height of capitals and digits. Segoe UI and Segoe UI Variable both use 0.7 em.
    pub fn cap_height(self) -> f32 {
        self.size() * 0.7
    }
}

/// Colour role; the theme decides the colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Text,
    Secondary,
    Label,
    Gpu,
    Cpu,
    Voltage,
    Slate,
    Amber,
    Coral,
}

/// Text and logo colour of an undervolt state.
pub fn badge_inks(tone: BadgeTone) -> (Ink, Ink) {
    match tone {
        BadgeTone::Undervolt => (Ink::Voltage, Ink::Voltage),
        BadgeTone::Neutral => (Ink::Secondary, Ink::Slate),
        BadgeTone::Pending | BadgeTone::CaptureReady => (Ink::Amber, Ink::Amber),
        BadgeTone::SafeMode | BadgeTone::Recording => (Ink::Coral, Ink::Coral),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub fn width(&self) -> f32 {
        self.right - self.left
    }
    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Text {
        text: String,
        font: Font,
        ink: Ink,
        /// Left edge.
        x: f32,
        width: f32,
        baseline: f32,
    },
    /// The mV logo. It stands on the baseline of the text before it, like a letter.
    Mark {
        x: f32,
        baseline: f32,
        ink: Ink,
    },
    /// A usage bar; `ratio` is `None` while the reading is missing.
    UsageBar {
        rect: Rect,
        ratio: Option<f32>,
        ink: Ink,
    },
    /// The coloured tick before `GPU` and `CPU` in the bar.
    Tick {
        rect: Rect,
        ink: Ink,
    },
    /// A thin line between groups of the bar.
    Separator {
        rect: Rect,
    },
    Graph {
        rect: Rect,
    },
}

impl Item {
    /// The area the item covers. For text that is its capitals and digits, which is what looks
    /// centred or cut off; no reading has letters that reach below the baseline by more than
    /// the space every layout leaves there.
    pub fn bounds(&self) -> Rect {
        match self {
            Self::Text {
                font,
                x,
                width,
                baseline,
                ..
            } => Rect {
                left: *x,
                top: baseline - font.cap_height(),
                right: x + width,
                bottom: *baseline,
            },
            Self::Mark { x, baseline, .. } => Rect {
                left: *x,
                top: baseline + MARK_BELOW - MARK_H,
                right: x + MARK_W,
                bottom: baseline + MARK_BELOW,
            },
            Self::UsageBar { rect, .. }
            | Self::Tick { rect, .. }
            | Self::Separator { rect }
            | Self::Graph { rect } => *rect,
        }
    }
}

/// Size of the drawn mV logo.
pub const MARK_W: f32 = 18.0;
pub const MARK_H: f32 = 9.6;
/// How far the round tip of its V reaches below the baseline.
const MARK_BELOW: f32 = 0.3;
/// Gap between a voltage and the logo that is its unit.
pub const MARK_UNIT_GAP: f32 = 4.0;
/// Gap between a state's name and the logo after it: wider, as the logo is no unit there.
pub const MARK_LABEL_GAP: f32 = 6.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub width: f32,
    pub height: f32,
    pub items: Vec<Item>,
}

impl Scene {
    /// Moves everything by `(dx, dy)`.
    pub fn offset(&mut self, dx: f32, dy: f32) {
        for item in &mut self.items {
            match item {
                Item::Text { x, baseline, .. } | Item::Mark { x, baseline, .. } => {
                    *x += dx;
                    *baseline += dy;
                }
                Item::UsageBar { rect, .. }
                | Item::Tick { rect, .. }
                | Item::Separator { rect }
                | Item::Graph { rect } => {
                    rect.left += dx;
                    rect.right += dx;
                    rect.top += dy;
                    rect.bottom += dy;
                }
            }
        }
    }
}

/// DirectWrite fonts of the HUD and the widths of texts set in them.
pub struct Fonts {
    factory: IDWriteFactory,
    typography: IDWriteTypography,
    formats: HashMap<Font, (IDWriteTextFormat, f32)>,
    widths: RefCell<HashMap<(Font, String), f32>>,
}

/// Remembered widths. Readings repeat, but a long session sees many; start over when full.
const MAX_WIDTHS: usize = 2_048;

impl Fonts {
    pub fn new() -> Result<Self, RenderError> {
        // SAFETY: Creates the shared factory; the family is a static string.
        unsafe {
            let factory: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).map_err(RenderError::from_win)?;
            let family = resolve_ui_font_family(&factory);
            Self::with_family(factory, family)
        }
    }

    pub(crate) fn with_family(
        factory: IDWriteFactory,
        family: PCWSTR,
    ) -> Result<Self, RenderError> {
        // SAFETY: Valid factory and a null-terminated family name; every HRESULT is checked.
        unsafe {
            let typography = factory.CreateTypography().map_err(RenderError::from_win)?;
            typography
                .AddFontFeature(DWRITE_FONT_FEATURE {
                    nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                    parameter: 1,
                })
                .map_err(RenderError::from_win)?;
            let mut fonts = Self {
                factory,
                typography,
                formats: HashMap::new(),
                widths: RefCell::default(),
            };
            for font in Font::ALL {
                let weight = match font {
                    Font::Hero
                    | Font::BarFps
                    | Font::Strong
                    | Font::StrongSmall
                    | Font::Label
                    | Font::BarStrong
                    | Font::BarLabel => DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    // Thinner strokes get lost between the dark edges on a bright game.
                    Font::Value | Font::Quiet | Font::Name | Font::BarValue | Font::BarQuiet => {
                        DWRITE_FONT_WEIGHT_MEDIUM
                    }
                };
                let format = create_text_format(&fonts.factory, family, weight, font.size())?;
                fonts.formats.insert(font, (format.clone(), 0.0));
                let mut line = [DWRITE_LINE_METRICS::default()];
                let mut lines = 0;
                fonts
                    .text_layout("0", font)?
                    .GetLineMetrics(Some(&mut line), &mut lines)
                    .map_err(RenderError::from_win)?;
                fonts.formats.insert(font, (format, line[0].baseline));
            }
            Ok(fonts)
        }
    }

    pub(crate) fn factory(&self) -> &IDWriteFactory {
        &self.factory
    }

    /// From the top of a text layout to its baseline.
    pub(crate) fn baseline(&self, font: Font) -> f32 {
        self.formats[&font].1
    }

    /// Text set with equally wide digits, so a changing number never moves its neighbours.
    pub(crate) fn text_layout(
        &self,
        text: &str,
        font: Font,
    ) -> Result<IDWriteTextLayout, RenderError> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: Valid factory, format and typography; the range covers the whole text.
        unsafe {
            let layout = self
                .factory
                .CreateTextLayout(&wide, &self.formats[&font].0, 4_096.0, 64.0)
                .map_err(RenderError::from_win)?;
            let _ = layout.SetTypography(
                &self.typography,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: wide.len() as u32,
                },
            );
            Ok(layout)
        }
    }

    pub fn width(&self, text: &str, font: Font) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let key = (font, text.to_string());
        if let Some(&w) = self.widths.borrow().get(&key) {
            return w;
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: A valid layout and out-pointer.
        let measured = self
            .text_layout(text, font)
            .and_then(|l| unsafe { l.GetMetrics(&mut metrics) }.map_err(RenderError::from_win));
        if measured.is_err() {
            // Painting the same text fails too and reports the error.
            return text.chars().count() as f32 * font.size() * 0.6;
        }
        let mut widths = self.widths.borrow_mut();
        if widths.len() >= MAX_WIDTHS {
            widths.clear();
        }
        widths.insert(key, metrics.width);
        metrics.width
    }

    /// `text`, shortened with `…` if it is wider than `room`.
    pub fn fit(&self, text: &str, font: Font, room: f32) -> String {
        if self.width(text, font) <= room {
            return text.to_string();
        }
        let chars: Vec<char> = text.chars().collect();
        (1..chars.len())
            .rev()
            .map(|n| {
                let short: String = chars[..n].iter().collect();
                format!("{}…", short.trim_end())
            })
            .find(|short| self.width(short, font) <= room)
            .unwrap_or_default()
    }

    /// `text` with its left edge at `x`.
    pub(crate) fn left(&self, text: &str, font: Font, ink: Ink, x: f32, baseline: f32) -> Item {
        Item::Text {
            width: self.width(text, font),
            text: text.to_string(),
            font,
            ink,
            x,
            baseline,
        }
    }

    /// `text` with its right edge at `right`.
    pub(crate) fn right(
        &self,
        text: &str,
        font: Font,
        ink: Ink,
        right: f32,
        baseline: f32,
    ) -> Item {
        let width = self.width(text, font);
        Item::Text {
            width,
            text: text.to_string(),
            font,
            ink,
            x: right - width,
            baseline,
        }
    }
}
