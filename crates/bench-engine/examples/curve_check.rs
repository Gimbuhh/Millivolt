//! Offline invariant checker. No tuner, GPU or service access.
use millivolt_shared::{
    MemorySpec, ProfileId, ReferenceCurveDocument, TuningProfile, adaptive, validate_profile,
};
use std::io::{self, BufRead};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut accepted = 0;
    let mut rejected = 0;
    let mut cards = 0;
    for line in io::stdin().lock().lines() {
        let r: ReferenceCurveDocument = serde_json::from_str(&line?)?;
        if let Some(family) = std::env::args().nth(1) {
            let mut count = 0;
            for def in millivolt_shared::list_presets()
                .iter()
                .filter(|p| p.id.starts_with(&family))
            {
                let id = millivolt_shared::PresetId::new(def.id)?;
                let (mv, mhz) = adaptive::preset_target(&r, &id)?;
                println!("{} {mv} mV {mhz} MHz", def.id);
                count += 1;
            }
            assert_eq!(count, 12);
        }
        let c = &r.curve;
        let mut per_card = 0;
        for (i, p) in c.iter().enumerate() {
            for q in c.iter().skip(i).step_by(4) {
                let Ok(curve) = adaptive::request(&r, p.mv, q.mhz) else {
                    rejected += 1;
                    continue;
                };
                let profile = TuningProfile {
                    id: ProfileId::new("simulation")?,
                    name: "Simulation".into(),
                    description: String::new(),
                    curve,
                    gpu: Default::default(),
                    memory: MemorySpec::OffsetMhz(500),
                };
                let Ok(doc) = adaptive::generate(&r, &profile) else {
                    rejected += 1;
                    continue;
                };
                validate_profile(&profile, Some(&r))?;
                assert_eq!(doc, adaptive::generate(&r, &profile)?);
                assert_eq!(doc.curve.len(), c.len());
                assert_eq!(doc.memory_offset, 500);
                let mut last = 0;
                let mut previous_offset = 0;
                for (j, (stock, point)) in c.iter().zip(&doc.curve).enumerate() {
                    let clock = point.mhz.unwrap();
                    assert_eq!(point.mv, stock.mv);
                    assert_eq!(clock as i32 - stock.mhz as i32, point.offset);
                    assert!(clock >= last && clock <= q.mhz);
                    assert!(c.binary_search_by_key(&clock, |x| x.mhz).is_ok());
                    if (stock.mhz - c[0].mhz) * 5 <= (c.last().unwrap().mhz - c[0].mhz) * 2 {
                        assert_eq!(point.offset, 0)
                    }
                    if j >= i {
                        assert_eq!(clock, q.mhz)
                    } else {
                        assert!(clock < q.mhz && clock >= stock.mhz)
                    }
                    assert!(point.offset <= 600 && point.offset <= previous_offset + 120);
                    previous_offset = point.offset;
                    last = clock;
                }
                accepted += 1;
                per_card += 1;
            }
        }
        assert!(per_card > 0, "no usable targets for card {cards}");
        cards += 1;
    }
    assert!(cards > 0 && rejected > 0);
    println!("{cards} references, {accepted} generated curves, {rejected} rejected targets");
    Ok(())
}
