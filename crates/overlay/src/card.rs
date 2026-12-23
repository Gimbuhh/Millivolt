//! The corner card: where every reading goes.
//!
//! Heights count capitals and digits, not line boxes, so the space around the content is even.
//! The size depends on the layout alone, never on the readings, so the card doesn't move while
//! they change.

use millivolt_shared::{OverlayBlockId, OverlayLayout};

use crate::format::{HardwareRowModel, HeaderBadge, MemoryStat, VerticalViewModel};
use crate::scene::{
    Font, Fonts, Ink, Item, MARK_LABEL_GAP, MARK_UNIT_GAP, MARK_W, Rect, Scene, badge_inks,
};

/// Space around the content.
pub const PAD: f32 = 10.0;
/// Card width, unless a wider graph asks for more.
pub const WIDTH: f32 = 232.0;
/// A line of readings.
const ROW: f32 = 9.0;
/// The line with the FPS number.
const HEADER: f32 = 16.0;
/// Between a reading and what belongs to the same row: name, usage bar, fan speed.
const INNER_GAP: f32 = 5.0;
const USAGE_BAR: f32 = 2.5;
/// Smallest space between two readings on a line.
const MIN_GAP: f32 = 6.0;

/// Between a memory label and its value.
const STAT_GAP: f32 = 4.0;
/// Furthest a memory value may stand from its label to line up with the columns above.
const MAX_STAT_GAP: f32 = 40.0;
/// Between two memory readings that follow each other.
const STATS_GAP: f32 = 12.0;
/// The widest usual memory value.
const WIDEST_STAT: &str = "99.9G";

/// The readings of one hardware row in display order, with the widest text each normally shows.
type Columns<'a> = [(Option<&'a str>, &'static str, Font, Ink); 5];

fn columns(row: &HardwareRowModel) -> Columns<'_> {
    [
        (row.usage_text.as_deref(), "100%", Font::Value, Ink::Text),
        (row.temp_text.as_deref(), "100°C", Font::Value, Ink::Text),
        (row.power_text.as_deref(), "999W", Font::Value, Ink::Text),
        (
            row.clock_text.as_deref(),
            "9999 MHz",
            Font::Quiet,
            Ink::Secondary,
        ),
        (
            row.fan_text.as_deref(),
            "9999 RPM",
            Font::Quiet,
            Ink::Secondary,
        ),
    ]
}

const USAGE: usize = 0;
const TEMP: usize = 1;
const POWER: usize = 2;
const FAN: usize = 4;

/// Right edges of the reading columns, shared by both hardware rows so they line up.
struct HardwareGrid {
    right: [f32; 5],
    /// The fan speed doesn't fit next to the other readings and gets a line of its own.
    fan_below: bool,
}

/// Where a memory reading goes.
#[derive(Clone, Copy)]
enum StatPlace {
    /// Label and value in columns of their own: the label's left edge, the value's right edge.
    Columns { label: f32, value: f32 },
    /// Close together, from this left edge.
    From(f32),
    /// Close together, up to this right edge.
    To(f32),
}

struct Card<'a> {
    fonts: &'a Fonts,
    left: f32,
    right: f32,
    y: f32,
    items: Vec<Item>,
}

/// The card for `vm`, as laid out by `layout`. Empty when the layout shows nothing.
pub fn build(layout: &OverlayLayout, vm: &VerticalViewModel, fonts: &Fonts) -> Scene {
    let graph = &layout.sections.frametime_graph;
    let width = if graph.enabled {
        (graph.width_dip as f32 + PAD * 2.0).max(WIDTH)
    } else {
        WIDTH
    };
    let mut card = Card {
        fonts,
        left: PAD,
        right: width - PAD,
        y: PAD,
        items: Vec::new(),
    };
    let rows: Vec<&HardwareRowModel> = [&vm.gpu, &vm.cpu].into_iter().flatten().collect();
    let grid = card.hardware_grid(&rows, vm.vram.as_ref().or(vm.ram.as_ref()));

    let has_memory = vm.vram.is_some() || vm.ram.is_some();
    let order: Vec<OverlayBlockId> = layout
        .effective_section_order()
        .into_iter()
        .filter(|block| match block {
            OverlayBlockId::FpsHeader => {
                vm.fps_value.is_some() || vm.one_pct_low.is_some() || vm.frametime_text.is_some()
            }
            OverlayBlockId::FrametimeGraph => graph.enabled,
            OverlayBlockId::Gpu => vm.gpu.as_ref().is_some_and(shows_anything),
            OverlayBlockId::Cpu => vm.cpu.as_ref().is_some_and(shows_anything),
            OverlayBlockId::Memory => has_memory,
            OverlayBlockId::UndervoltBadge => vm.badge.is_some(),
        })
        .collect();

    let is_hw = |b: OverlayBlockId| matches!(b, OverlayBlockId::Gpu | OverlayBlockId::Cpu);
    let mut previous: Option<OverlayBlockId> = None;
    let mut i = 0;
    while i < order.len() {
        let block = order[i];
        if let Some(previous) = previous {
            card.y += match (previous, block) {
                (OverlayBlockId::FpsHeader, OverlayBlockId::FrametimeGraph) => 8.0,
                // The graph has room of its own above and below its line.
                (OverlayBlockId::FrametimeGraph, _) | (_, OverlayBlockId::FrametimeGraph) => 9.0,
                // Text next to the big number needs more air.
                (OverlayBlockId::FpsHeader, _) | (_, OverlayBlockId::FpsHeader) => 12.0,
                (a, b) if is_hw(a) != is_hw(b) => 11.0,
                (a, b) if is_hw(a) && is_hw(b) && has_two_lines(&rows, layout) => 11.0,
                _ => 9.0,
            };
        }
        match block {
            OverlayBlockId::FpsHeader => card.header(vm),
            OverlayBlockId::FrametimeGraph => {
                let height = (graph.height_dip as f32).clamp(14.0, 120.0);
                card.items.push(Item::Graph {
                    rect: Rect {
                        left: card.left,
                        top: card.y,
                        right: card.right,
                        bottom: card.y + height,
                    },
                });
                card.y += height;
            }
            OverlayBlockId::Gpu | OverlayBlockId::Cpu => {
                let (row, ink) = if block == OverlayBlockId::Gpu {
                    (&vm.gpu, Ink::Gpu)
                } else {
                    (&vm.cpu, Ink::Cpu)
                };
                if let Some(row) = row {
                    card.hardware(row, ink, &grid, layout.sections.usage_bars);
                }
            }
            OverlayBlockId::Memory | OverlayBlockId::UndervoltBadge => {
                // Next to each other in the order, the two share a line.
                let other = order.get(i + 1).copied();
                let shared = matches!(
                    (block, other),
                    (OverlayBlockId::Memory, Some(OverlayBlockId::UndervoltBadge))
                        | (OverlayBlockId::UndervoltBadge, Some(OverlayBlockId::Memory))
                );
                let memory: Vec<&MemoryStat> = [&vm.vram, &vm.ram].into_iter().flatten().collect();
                match (&vm.badge, shared, block) {
                    (Some(badge), true, _) => {
                        card.memory_and_badge(
                            &memory,
                            badge,
                            block == OverlayBlockId::UndervoltBadge,
                            &grid,
                        );
                        i += 1;
                    }
                    (Some(badge), false, OverlayBlockId::UndervoltBadge) => card.badge_row(badge),
                    _ => card.memory_row(&memory, &grid),
                }
                card.y += ROW;
            }
        }
        previous = Some(block);
        i += 1;
    }

    if card.items.is_empty() {
        return Scene::default();
    }
    Scene {
        width,
        height: (card.y + PAD).ceil(),
        items: card.items,
    }
}

fn shows_anything(row: &HardwareRowModel) -> bool {
    row.name_text.is_some() || columns(row).iter().any(|c| c.0.is_some())
}

/// Whether a hardware row takes more than its line of readings; then rows sit further apart, so
/// it stays clear what belongs together.
fn has_two_lines(rows: &[&HardwareRowModel], layout: &OverlayLayout) -> bool {
    layout.sections.usage_bars || rows.iter().any(|r| r.name_text.is_some())
}

impl Card<'_> {
    fn width(&self, text: &str, font: Font) -> f32 {
        self.fonts.width(text, font)
    }

    fn text(&mut self, text: &str, font: Font, ink: Ink, x: f32, baseline: f32) -> f32 {
        let item = self.fonts.left(text, font, ink, x, baseline);
        let right = item.bounds().right;
        self.items.push(item);
        right
    }

    fn text_right(&mut self, text: &str, font: Font, ink: Ink, right: f32, baseline: f32) -> f32 {
        let item = self.fonts.right(text, font, ink, right, baseline);
        let left = item.bounds().left;
        self.items.push(item);
        left
    }

    /// What every text on the current line of readings stands on, whatever its size: centring
    /// each size by itself puts neighbours a pixel apart.
    fn baseline(&self) -> f32 {
        self.y + (ROW + Font::Value.cap_height()) * 0.5
    }

    fn header(&mut self, vm: &VerticalViewModel) {
        let Some(fps) = &vm.fps_value else {
            // Without the big number, this is a line like the others.
            let base = self.baseline();
            match (&vm.one_pct_low, &vm.frametime_text) {
                (Some(low), Some(time)) => {
                    let x = self.text("1% low", Font::Quiet, Ink::Label, self.left, base);
                    self.text(low, Font::Strong, Ink::Text, x + 4.0, base);
                    self.text_right(time, Font::Strong, Ink::Text, self.right, base);
                }
                (Some(value), None) => {
                    self.text("1% low", Font::Quiet, Ink::Label, self.left, base);
                    self.text_right(value, Font::Strong, Ink::Text, self.right, base);
                }
                (None, Some(value)) => {
                    self.text("Frame time", Font::Quiet, Ink::Label, self.left, base);
                    self.text_right(value, Font::Strong, Ink::Text, self.right, base);
                }
                (None, None) => {}
            }
            self.y += ROW;
            return;
        };
        let base = self.y + (HEADER + Font::Hero.cap_height()) * 0.5;
        let x = self.text(fps, Font::Hero, Ink::Text, self.left, base);
        self.text("FPS", Font::Label, Ink::Gpu, x + 4.0, base);

        let mut right = self.right;
        if let Some(time) = &vm.frametime_text {
            self.text_right(time, Font::Strong, Ink::Text, right, base);
            // A fixed slot, so the 1% low stays put while the frame time changes.
            let slot = self
                .width("99.9 ms", Font::Strong)
                .max(self.width(time, Font::Strong));
            right -= slot + 10.0;
        }
        if let Some(low) = &vm.one_pct_low {
            let slot = self
                .width("999", Font::Strong)
                .max(self.width(low, Font::Strong));
            let x = right - slot;
            self.text(low, Font::Strong, Ink::Text, x, base);
            self.text_right("1% low", Font::Quiet, Ink::Label, x - 4.0, base);
        }
        self.y += HEADER;
    }

    fn hardware_grid(
        &self,
        rows: &[&HardwareRowModel],
        memory: Option<&MemoryStat>,
    ) -> HardwareGrid {
        // Every column is as wide as its widest normal text, or wider if a reading is.
        let mut slots = [0.0f32; 5];
        let mut tag = 0.0f32;
        for row in rows {
            tag = tag.max(self.width(row.tag, Font::Label));
            for (slot, (text, widest, font, _)) in slots.iter_mut().zip(columns(row)) {
                if let Some(text) = text {
                    *slot = slot
                        .max(self.width(widest, font))
                        .max(self.width(text, font));
                }
            }
        }
        let shown = |slots: &[f32; 5]| slots.iter().filter(|w| **w > 0.0).count() as f32;
        let room = |slots: &[f32; 5]| {
            (self.right - self.left - tag - slots.iter().sum::<f32>()) / shown(slots).max(1.0)
        };
        // Decided from the widest normal texts of the columns shown, so it never flips.
        let fan_below = slots[FAN] > 0.0 && room(&slots) < MIN_GAP;
        if fan_below {
            slots[FAN] = 0.0;
        }
        let mut gap = room(&slots);
        let mut x = self.left + tag;
        // The first memory value stands under the usage. If that is a hair too tight, the usage
        // moves a little and the other columns share the rest.
        if let Some(memory) = memory
            && slots[USAGE] > 0.0
            && shown(&slots) > 1.0
        {
            let wanted = self.width(memory.label, Font::Label)
                + STAT_GAP
                + self.width(WIDEST_STAT, Font::Value)
                - tag
                - slots[USAGE];
            let extra = wanted - gap;
            let rest = gap - extra / (shown(&slots) - 1.0);
            if extra > 0.0 && rest >= MIN_GAP {
                x += extra + gap - rest;
                gap = rest;
            }
        }
        let mut right = [0.0; 5];
        for (right, slot) in right.iter_mut().zip(slots) {
            if slot > 0.0 {
                x += gap + slot;
                *right = x;
            }
        }
        HardwareGrid { right, fan_below }
    }

    fn hardware(&mut self, row: &HardwareRowModel, ink: Ink, grid: &HardwareGrid, bars: bool) {
        let label = self.baseline();
        let readings = columns(row);
        let has_readings = readings.iter().any(|c| c.0.is_some());
        if let Some(name) = &row.name_text {
            if has_readings {
                let name = self.fonts.fit(name, Font::Name, self.right - self.left);
                self.text(&name, Font::Name, Ink::Label, self.left, label);
                self.y += ROW + INNER_GAP;
            } else {
                let tag = self.text(row.tag, Font::Label, ink, self.left, label);
                let name = self.fonts.fit(name, Font::Name, self.right - tag - MIN_GAP);
                self.text_right(&name, Font::Name, Ink::Text, self.right, label);
                self.y += ROW;
                return;
            }
        }

        let only_fan = grid.fan_below && readings[..FAN].iter().all(|c| c.0.is_none());
        if !only_fan {
            let base = self.baseline();
            self.text(row.tag, Font::Label, ink, self.left, base);
            for (i, (text, _, font, ink)) in readings.into_iter().enumerate() {
                if let Some(text) = text
                    && !(i == FAN && grid.fan_below)
                {
                    self.text_right(text, font, ink, grid.right[i], base);
                }
            }
            self.y += ROW;
            if bars && row.usage_text.is_some() {
                self.y += INNER_GAP - 1.0;
                self.items.push(Item::UsageBar {
                    rect: Rect {
                        left: self.left,
                        top: self.y,
                        right: self.right,
                        bottom: self.y + USAGE_BAR,
                    },
                    ratio: row.usage_ratio,
                    ink,
                });
                self.y += USAGE_BAR;
            }
        }
        if grid.fan_below
            && let Some(fan) = &row.fan_text
        {
            if !only_fan {
                self.y += INNER_GAP + 1.0;
            }
            let base = self.baseline();
            let caption = if only_fan { row.tag } else { "Fan" };
            let (font, tint) = if only_fan {
                (Font::Label, ink)
            } else {
                (Font::Quiet, Ink::Label)
            };
            self.text(caption, font, tint, self.left, base);
            self.text_right(fan, Font::Quiet, Ink::Secondary, self.right, base);
            self.y += ROW;
        }
    }

    fn stat_label_width(&self, stat: &MemoryStat) -> f32 {
        self.width(stat.label, Font::Label)
    }

    /// Room for the value of `stat`, so its label stays put while it changes.
    fn stat_value_width(&self, stat: &MemoryStat) -> f32 {
        self.width(WIDEST_STAT, Font::Value)
            .max(self.width(&stat.used, Font::Value))
    }

    fn stat_width(&self, stat: &MemoryStat) -> f32 {
        self.stat_label_width(stat) + STAT_GAP + self.stat_value_width(stat)
    }

    fn stat(&mut self, stat: &MemoryStat, place: StatPlace) {
        let base = self.baseline();
        match place {
            StatPlace::Columns { label, value } => {
                self.text(stat.label, Font::Label, Ink::Label, label, base);
                self.text_right(&stat.used, Font::Value, Ink::Text, value, base);
            }
            StatPlace::From(x) => {
                let end = self.text(stat.label, Font::Label, Ink::Label, x, base);
                self.text(&stat.used, Font::Value, Ink::Text, end + STAT_GAP, base);
            }
            StatPlace::To(right) => {
                let value = self.text_right(&stat.used, Font::Value, Ink::Text, right, base);
                self.text_right(stat.label, Font::Label, Ink::Label, value - STAT_GAP, base);
            }
        }
    }

    /// The left and right edge of the space `stat` takes, whatever its value is.
    fn stat_edges(&self, stat: &MemoryStat, place: StatPlace) -> (f32, f32) {
        match place {
            StatPlace::Columns { label, value } => (label, value),
            StatPlace::From(x) => (x, x + self.stat_width(stat)),
            StatPlace::To(right) => (right - self.stat_width(stat), right),
        }
    }

    /// `label` and `value` as columns, if they stand well next to each other: not too close, not
    /// too far apart.
    fn in_columns(&self, stat: &MemoryStat, label: f32, value: f32) -> Option<StatPlace> {
        let gap = value - self.stat_value_width(stat) - label - self.stat_label_width(stat);
        // Rounding aside.
        (STAT_GAP - 0.01..=MAX_STAT_GAP)
            .contains(&gap)
            .then_some(StatPlace::Columns { label, value })
    }

    /// The first memory reading from the left edge, with its value under the usage.
    fn under_usage(&self, stat: &MemoryStat, grid: &HardwareGrid) -> Option<StatPlace> {
        self.in_columns(stat, self.left, grid.right[USAGE])
    }

    /// The second memory reading between `from` and `to`: its label under the temperature and
    /// its value under the power, or else both together with the value under any column.
    fn second_place(
        &self,
        stat: &MemoryStat,
        grid: &HardwareGrid,
        from: f32,
        to: f32,
    ) -> Option<StatPlace> {
        let label = grid.right[TEMP] - self.stat_label_width(stat);
        self.in_columns(stat, label, grid.right[POWER])
            .into_iter()
            .chain(grid.right.iter().rev().map(|&right| StatPlace::To(right)))
            .find(|place| {
                let (left, right) = self.stat_edges(stat, *place);
                left >= from && right <= to
            })
    }

    /// Memory from the left edge, in the columns above where that fits, ending before `to`.
    fn stats_in_columns(
        &self,
        stats: &[&MemoryStat],
        grid: &HardwareGrid,
        to: f32,
    ) -> Option<Vec<StatPlace>> {
        let (first, rest) = stats.split_first()?;
        self.under_usage(first, grid)
            .into_iter()
            .chain([StatPlace::From(self.left)])
            .find_map(|place| {
                let (_, end) = self.stat_edges(first, place);
                let mut places = vec![place];
                if let Some(second) = rest.first() {
                    places.push(self.second_place(second, grid, end + STATS_GAP, to)?);
                }
                (end <= to).then_some(places)
            })
    }

    /// Memory on a line of its own.
    fn memory_row(&mut self, stats: &[&MemoryStat], grid: &HardwareGrid) {
        match stats {
            [only] => {
                let base = self.baseline();
                self.text(only.label, Font::Label, Ink::Label, self.left, base);
                self.text_right(&only.used, Font::Value, Ink::Text, self.right, base);
            }
            [first, second] => {
                if let Some(places) = self.stats_in_columns(stats, grid, self.right + 0.01) {
                    for (stat, place) in stats.iter().zip(places) {
                        self.stat(stat, place);
                    }
                } else {
                    self.stat(first, StatPlace::From(self.left));
                    self.stat(second, StatPlace::To(self.right));
                }
            }
            _ => {}
        }
    }

    fn badge_width(&self, badge: &HeaderBadge, label: &str, mark: bool) -> f32 {
        let text = self.width(label, Font::Strong);
        match (badge.mark_is_unit, mark) {
            (true, _) => text + MARK_UNIT_GAP + MARK_W,
            (false, true) => MARK_W + MARK_LABEL_GAP + text,
            (false, false) => text,
        }
    }

    /// The undervolt state from `x`, with the logo as its unit or in front of it.
    fn badge(&mut self, badge: &HeaderBadge, label: &str, mark: bool, x: f32) {
        let (ink, mark_ink) = badge_inks(badge.tone);
        let base = self.baseline();
        let cy = self.y + ROW * 0.5;
        if badge.mark_is_unit {
            let end = self.text(label, Font::Strong, ink, x, base);
            self.items.push(Item::Mark {
                x: end + MARK_UNIT_GAP,
                cy,
                ink: mark_ink,
            });
            return;
        }
        let mut x = x;
        if mark {
            self.items.push(Item::Mark {
                x,
                cy,
                ink: mark_ink,
            });
            x += MARK_W + MARK_LABEL_GAP;
        }
        self.text(label, Font::Strong, ink, x, base);
    }

    /// The undervolt state on a line of its own: what it is on the left, its value on the right.
    fn badge_row(&mut self, badge: &HeaderBadge) {
        let width = self.badge_width(badge, &badge.label, true);
        let x = self.right - width;
        let caption = self
            .fonts
            .fit(&badge.sublabel, Font::Label, x - MIN_GAP - self.left);
        let base = self.baseline();
        self.text(&caption, Font::Label, Ink::Label, self.left, base);
        self.badge(badge, &badge.label, true, x);
    }

    fn memory_and_badge(
        &mut self,
        stats: &[&MemoryStat],
        badge: &HeaderBadge,
        badge_first: bool,
        grid: &HardwareGrid,
    ) {
        // A running capture needs the whole line.
        if badge.is_capture() {
            self.badge_row(badge);
            return;
        }
        if !badge_first {
            let left = self.right - self.badge_width(badge, &badge.label, true);
            if let Some(places) = self.stats_in_columns(stats, grid, left - MIN_GAP) {
                for (stat, place) in stats.iter().zip(places) {
                    self.stat(stat, place);
                }
                self.badge(badge, &badge.label, true, left);
                return;
            }
        }
        // A long state needs the space: everything moves together.
        let memory: f32 = stats.iter().map(|s| self.stat_width(s)).sum::<f32>()
            + STATS_GAP * stats.len().saturating_sub(1) as f32;
        let room = self.right - self.left - memory - STATS_GAP;
        // It drops the logo first, then its last letters.
        let mark = self.badge_width(badge, &badge.label, true) <= room;
        let label = if self.badge_width(badge, &badge.label, mark) <= room {
            badge.label.clone()
        } else {
            self.fonts.fit(&badge.label, Font::Strong, room)
        };
        if badge_first {
            self.badge(badge, &label, mark, self.left);
            let mut right = self.right;
            for stat in stats.iter().rev() {
                self.stat(stat, StatPlace::To(right));
                right -= self.stat_width(stat) + STATS_GAP;
            }
        } else {
            let mut x = self.left;
            for stat in stats {
                let end = x + self.stat_width(stat);
                // The first value stays under the usage if that takes no more space.
                let place = self
                    .under_usage(stat, grid)
                    .filter(|p| x == self.left && self.stat_edges(stat, *p).1 <= end + 1.0);
                self.stat(stat, place.unwrap_or(StatPlace::From(x)));
                x = end + STATS_GAP;
            }
            let width = self.badge_width(badge, &label, mark);
            self.badge(badge, &label, mark, self.right - width);
        }
    }
}
