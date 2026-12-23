//! The top bar: where every reading goes on its single line.

use millivolt_shared::{OverlayBlockId, OverlayLayout};

use crate::format::{HeaderBadge, HorizontalHwChip, HorizontalViewModel, MemoryStat};
use crate::scene::{
    Font, Fonts, Ink, Item, MARK_LABEL_GAP, MARK_UNIT_GAP, MARK_W, Rect, Scene, badge_inks,
};

pub const HEIGHT: f32 = 32.0;
/// Space before the first and after the last reading.
pub const PAD_X: f32 = 14.0;
const SEPARATOR: f32 = 18.0;
/// The graph gives up width down to this before the whole bar is drawn smaller.
pub const MIN_GRAPH: f32 = 56.0;
const GRAPH_INSET: f32 = 6.5;
const READING_GAP: f32 = 4.5;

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
                bar.hardware("GPU", chip, "9999 MHz", Ink::Gpu);
            }
            OverlayBlockId::Cpu => {
                let Some(chip) = &vm.cpu else { continue };
                bar.separate();
                bar.hardware("CPU", chip, "9.99 GHz", Ink::Cpu);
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
        (HEIGHT + Font::Value.cap_height()) * 0.5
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
            .left(text, Font::Label, ink, self.x, Self::baseline());
        self.x = item.bounds().right;
        self.items.push(item);
    }

    /// `text` at the right of a slot as wide as `widest`, or wider if the text is, so numbers
    /// can gain and lose digits without moving what comes after them.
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
                self.x += 6.0;
            }
            self.value(time, "99.9ms", Font::Quiet, Ink::Secondary);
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

    fn hardware(&mut self, tag: &str, chip: &HorizontalHwChip, clock: &str, ink: Ink) {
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
        self.x += 5.0;
        let mut first = true;
        for (text, widest) in [
            (&chip.temp, "99°"),
            (&chip.usage, "100%"),
            (&chip.power, "999W"),
            (&chip.clock, clock),
            (&chip.fan, "9999 RPM"),
        ] {
            let Some(text) = text else { continue };
            if !first {
                self.x += READING_GAP;
            }
            self.value(text, widest, Font::Value, Ink::Text);
            first = false;
        }
    }

    fn memory(&mut self, stats: &[&MemoryStat]) {
        for (i, stat) in stats.iter().enumerate() {
            if i > 0 {
                self.x += 9.0;
            }
            self.label(stat.label, Ink::Label);
            self.x += READING_GAP;
            self.value(&stat.used, "99.9G", Font::Value, Ink::Text);
        }
    }

    fn badge(&mut self, badge: &HeaderBadge) {
        let (ink, mark_ink) = badge_inks(badge.tone);
        let mark = |x: f32, items: &mut Vec<Item>| {
            items.push(Item::Mark {
                x,
                cy: HEIGHT * 0.5,
                ink: mark_ink,
            });
        };
        if !badge.mark_is_unit {
            mark(self.x, &mut self.items);
            self.x += MARK_W + MARK_LABEL_GAP;
        }
        let item = self
            .fonts
            .left(&badge.label, Font::Strong, ink, self.x, Self::baseline());
        self.x = item.bounds().right;
        self.items.push(item);
        if badge.mark_is_unit {
            self.x += MARK_UNIT_GAP;
            mark(self.x, &mut self.items);
            self.x += MARK_W;
        }
    }
}
