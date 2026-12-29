//! The top bar: where every reading goes on its single line.

use millivolt_shared::{OverlayBlockId, OverlayLayout};

use crate::format::{BadgeTone, HeaderBadge, HorizontalHwChip, HorizontalViewModel, MemoryStat};
use crate::scene::{Font, Fonts, Ink, Item, MARK_W, Rect, Scene, badge_inks};

pub const HEIGHT: f32 = 34.0;
/// Space before the first and after the last reading.
pub const PAD_X: f32 = 14.0;
const SEPARATOR: f32 = 18.0;
/// The graph gives up width down to this before the whole bar is drawn smaller.
pub const MIN_GRAPH: f32 = 56.0;
const GRAPH_INSET: f32 = 6.5;
const READING_GAP: f32 = 5.0;
const LABEL_VALUE_GAP: f32 = 4.0;
const MEMORY_PAIR_GAP: f32 = 16.0;

/// The states the bar's window leaves room for, so a changing state never cuts it off.
const WIDEST_STATES: [(&str, bool); 6] = [
    ("SAFE MODE", false),
    ("9999", true),
    ("Stock", false),
    ("120s", false),
    ("REC 99:59/99:59", false),
    ("WWWWWWWWWWW…", false),
];

struct Bar<'a> {
    fonts: &'a Fonts,
    x: f32,
    baseline: f32,
    items: Vec<Item>,
}

/// The bar for `vm`, with a graph of `graph_width` DIP. Its width is what the content needs,
/// padding included. Empty when the layout shows nothing.
pub fn build(
    layout: &OverlayLayout,
    vm: &HorizontalViewModel,
    graph_width: f32,
    fonts: &Fonts,
) -> Scene {
    let lead = if vm.fps_value.is_some() {
        Font::BarFps
    } else {
        Font::BarValue
    };
    let mut bar = Bar {
        fonts,
        x: PAD_X,
        baseline: (HEIGHT + lead.cap_height()) * 0.5,
        items: Vec::new(),
    };
    let graph = layout.sections.frametime_graph.enabled;
    let mut frames_done = false;
    for block in layout.effective_section_order() {
        let before = bar.items.len();
        match block {
            // FPS, frame time and graph are one group, where the first of them is.
            OverlayBlockId::FpsHeader | OverlayBlockId::FrametimeGraph => {
                if frames_done || !(vm.fps_value.is_some() || vm.frametime_text.is_some() || graph)
                {
                    continue;
                }
                frames_done = true;
                bar.separate();
                bar.frames(vm, graph.then_some(graph_width));
            }
            OverlayBlockId::Gpu => {
                let Some(chip) = &vm.gpu else { continue };
                bar.separate();
                bar.hardware("GPU", chip, Ink::Gpu);
            }
            OverlayBlockId::Cpu => {
                let Some(chip) = &vm.cpu else { continue };
                bar.separate();
                bar.hardware("CPU", chip, Ink::Cpu);
            }
            OverlayBlockId::Memory => {
                let stats: Vec<&MemoryStat> = [&vm.vram, &vm.ram].into_iter().flatten().collect();
                if stats.is_empty() {
                    continue;
                }
                bar.separate();
                bar.memory(&stats);
            }
            OverlayBlockId::UndervoltBadge => {
                let Some(badge) = &vm.badge else { continue };
                bar.separate();
                bar.badge(badge);
            }
        }
        debug_assert!(bar.items.len() > before);
    }
    if bar.items.is_empty() {
        return Scene::default();
    }
    Scene {
        width: bar.x + PAD_X,
        height: HEIGHT,
        items: bar.items,
    }
}

/// The width the window needs so that no reading and no state is ever cut off.
pub fn widest(layout: &OverlayLayout, graph_width: f32, fonts: &Fonts) -> f32 {
    let mut vm = crate::format::build_horizontal_view(layout, None, None);
    let Some(badge) = vm.badge.clone() else {
        return build(layout, &vm, graph_width, fonts).width;
    };
    WIDEST_STATES
        .iter()
        .map(|&(label, mark_is_unit)| {
            vm.badge = Some(HeaderBadge {
                label: label.into(),
                mark_is_unit,
                ..badge.clone()
            });
            build(layout, &vm, graph_width, fonts).width
        })
        .fold(0.0, f32::max)
}

impl Bar<'_> {
    /// Shared baseline for every text item in the bar so numbers and labels never drift apart
    /// across Size levels when baselines snap to whole pixels.
    fn baseline(&self) -> f32 {
        self.baseline
    }

    fn separate(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let x = self.x + SEPARATOR * 0.5;
        self.items.push(Item::Separator {
            rect: Rect {
                left: x - 0.5,
                top: HEIGHT * 0.5 - 6.0,
                right: x + 0.5,
                bottom: HEIGHT * 0.5 + 6.0,
            },
        });
        self.x += SEPARATOR;
    }

    fn label(&mut self, text: &str, ink: Ink) {
        let item = self
            .fonts
            .left(text, Font::BarLabel, ink, self.x, self.baseline());
        self.x = item.bounds().right;
        self.items.push(item);
    }

    /// `text` at the right of a slot as wide as `widest`, or wider if the text is, so rapidly
    /// changing numbers (FPS, frame time) can gain and lose digits without moving what follows.
    fn value(&mut self, text: &str, widest: &str, font: Font, ink: Ink) {
        let slot = self
            .fonts
            .width(widest, font)
            .max(self.fonts.width(text, font));
        self.x += slot;
        let item = self.fonts.right(text, font, ink, self.x, self.baseline());
        self.items.push(item);
    }

    fn frames(&mut self, vm: &HorizontalViewModel, graph: Option<f32>) {
        let mut text = false;
        if let Some(fps) = &vm.fps_value {
            if self.items.is_empty() {
                // Three digits balance the end padding. A fourth extends into the
                // left inset, keeping the label, graph and bar stationary.
                let font = Font::BarFps;
                self.x += self.fonts.width("999", font);
                self.items.push(
                    self.fonts
                        .right(fps, font, Ink::Text, self.x, self.baseline()),
                );
            } else {
                self.value(fps, "9999", Font::BarFps, Ink::Text);
            }
            self.x += 3.5;
            self.label("FPS", Ink::Label);
            text = true;
        }
        if let Some(time) = &vm.frametime_text {
            if text {
                self.x += 8.0;
            }
            self.value(time, "9999ms", Font::BarQuiet, Ink::Secondary);
            text = true;
        }
        if let Some(width) = graph {
            if text {
                self.x += 9.0;
            }
            self.items.push(Item::Graph {
                rect: Rect {
                    left: self.x,
                    top: GRAPH_INSET,
                    right: self.x + width,
                    bottom: HEIGHT - GRAPH_INSET,
                },
            });
            self.x += width;
        }
    }

    fn hardware(&mut self, tag: &str, chip: &HorizontalHwChip, ink: Ink) {
        self.items.push(Item::Tick {
            rect: Rect {
                left: self.x,
                top: HEIGHT * 0.5 - 6.0,
                right: self.x + 2.5,
                bottom: HEIGHT * 0.5 + 6.0,
            },
            ink,
        });
        self.x += 7.0;
        self.label(tag, ink);
        self.x += 7.0;
        let mut first = true;
        let clock = if tag == "GPU" { "9999 MHz" } else { "9.99 GHz" };
        for (reading, widest) in [
            (&chip.usage, "100%"),
            (&chip.temp, "100°"),
            (&chip.power, "999W"),
            (&chip.clock, clock),
            (&chip.fan, "9999 RPM"),
        ] {
            let Some(text) = reading else { continue };
            if !first {
                self.x += READING_GAP;
            }
            self.value(text, widest, Font::BarValue, Ink::Text);
            first = false;
        }
    }

    fn memory(&mut self, stats: &[&MemoryStat]) {
        for (i, stat) in stats.iter().enumerate() {
            if i > 0 {
                self.x += MEMORY_PAIR_GAP;
            }
            self.label(stat.label, Ink::Label);
            self.x += LABEL_VALUE_GAP;
            let widest = if stat.label == "VRAM" {
                "99.9G"
            } else {
                "999.9G"
            };
            self.value(&stat.used, widest, Font::BarValue, Ink::Text);
        }
    }

    fn badge(&mut self, badge: &HeaderBadge) {
        let (ink, mark_ink) = badge_inks(badge.tone);
        let widest = match badge.tone {
            BadgeTone::Pending => "120s",
            BadgeTone::Recording if badge.label.contains('/') => "REC 99:59/99:59",
            BadgeTone::Recording => "REC 99:59",
            _ if badge.mark_is_unit => "9999",
            _ => &badge.label,
        };
        self.value(&badge.label, widest, Font::BarStrong, ink);
        self.x += badge.mark_gap() + 1.5;
        self.items.push(Item::Mark {
            x: self.x,
            baseline: self.baseline(),
            ink: mark_ink,
        });
        self.x += MARK_W;
    }
}
