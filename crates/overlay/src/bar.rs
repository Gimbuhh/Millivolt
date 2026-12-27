//! The top bar: where every reading goes on its single line.

use millivolt_shared::{OverlayBlockId, OverlayLayout};

use crate::format::{HeaderBadge, HorizontalHwChip, HorizontalViewModel, MemoryStat};
use crate::scene::{Font, Fonts, Ink, Item, MARK_W, Rect, Scene, badge_inks};

pub const HEIGHT: f32 = 34.0;
/// Space before the first and after the last reading.
pub const PAD_X: f32 = 14.0;
const SEPARATOR: f32 = 18.0;
/// The graph gives up width down to this before the whole bar is drawn smaller.
pub const MIN_GRAPH: f32 = 56.0;
const GRAPH_INSET: f32 = 6.5;
const READING_GAP: f32 = 8.5;
const LABEL_VALUE_GAP: f32 = 5.0;
const MEMORY_PAIR_GAP: f32 = 12.0;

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
    let mut bar = Bar {
        fonts,
        x: PAD_X,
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
    let set = |value: &mut Option<String>, text: &str| {
        if value.is_some() {
            *value = Some(text.into());
        }
    };
    set(&mut vm.fps_value, "9999");
    set(&mut vm.frametime_text, "9999ms");
    for (chip, clock) in [(&mut vm.gpu, "9999 MHz"), (&mut vm.cpu, "9.99 GHz")] {
        let Some(chip) = chip else { continue };
        set(&mut chip.temp, "100°");
        set(&mut chip.usage, "100%");
        set(&mut chip.power, "999W");
        set(&mut chip.clock, clock);
        set(&mut chip.fan, "9999 RPM");
    }
    for (stat, text) in [(&mut vm.vram, "99.9G"), (&mut vm.ram, "999.9G")] {
        if let Some(stat) = stat {
            stat.used = text.into();
        }
    }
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
    /// What every text stands on, whatever its size: centring each size by itself puts
    /// neighbours a pixel apart.
    fn baseline() -> f32 {
        (HEIGHT + Font::BarValue.cap_height()) * 0.5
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
            .left(text, Font::BarLabel, ink, self.x, Self::baseline());
        self.x = item.bounds().right;
        self.items.push(item);
    }

    fn text(&mut self, text: &str, font: Font, ink: Ink) {
        let item = self.fonts.left(text, font, ink, self.x, Self::baseline());
        self.x = item.bounds().right;
        self.items.push(item);
    }

    /// `text` at the left of a slot as wide as `widest`, so the gap before it stays even while
    /// what follows (such as the graph) never moves when digits change.
    fn value_left(&mut self, text: &str, widest: &str, font: Font, ink: Ink) {
        let slot = self
            .fonts
            .width(widest, font)
            .max(self.fonts.width(text, font));
        let item = self.fonts.left(text, font, ink, self.x, Self::baseline());
        self.x += slot;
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
        let item = self.fonts.right(text, font, ink, self.x, Self::baseline());
        self.items.push(item);
    }

    fn frames(&mut self, vm: &HorizontalViewModel, graph: Option<f32>) {
        let mut text = false;
        if let Some(fps) = &vm.fps_value {
            self.value(fps, "999", Font::BarFps, Ink::Text);
            self.x += 3.5;
            self.label("FPS", Ink::Label);
            text = true;
        }
        if let Some(time) = &vm.frametime_text {
            if text {
                self.x += 8.0;
            }
            self.value_left(time, "99.9ms", Font::BarQuiet, Ink::Secondary);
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
        for text in [&chip.usage, &chip.temp, &chip.power, &chip.clock, &chip.fan]
            .into_iter()
            .flatten()
        {
            if !first {
                self.x += READING_GAP;
            }
            self.text(text, Font::BarValue, Ink::Text);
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
            self.text(&stat.used, Font::BarValue, Ink::Text);
        }
    }

    fn badge(&mut self, badge: &HeaderBadge) {
        let (ink, mark_ink) = badge_inks(badge.tone);
        let item = self
            .fonts
            .left(&badge.label, Font::BarStrong, ink, self.x, Self::baseline());
        self.x = item.bounds().right + badge.mark_gap() + 1.5;
        self.items.push(item);
        self.items.push(Item::Mark {
            x: self.x,
            baseline: Self::baseline(),
            ink: mark_ink,
        });
        self.x += MARK_W;
    }
}
