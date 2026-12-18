//! Reader for the local Blender bake. Draw ranges count elements. Pose offsets are in bytes.
use std::ops::Range;

pub const FRAMES: usize = 16 * super::FPS;
// Camera matrix, lens/time/room vector, then 32 rigid transforms.
pub const POSE: usize = 64 + 16 + 32 * 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub offset: u64,
    pub room: u32,
}
impl Frame {
    pub fn lookup(rooms: &[u32; FRAMES], number: usize) -> Option<Self> {
        let index = number.checked_sub(1)?;
        let room = *rooms.get(index)?;
        Some(Self {
            offset: (index * POSE) as u64,
            room,
        })
    }
}

#[derive(Clone)]
pub struct Draw {
    pub indices: Range<u32>,
    pub instances: Range<u32>,
    pub layer: u32,
}
pub struct Scene<'a> {
    pub draws: Vec<Draw>,
    pub vertices: &'a [u8],
    pub indices: &'a [u8],
    pub instances: &'a [u8],
    pub rooms: [u32; FRAMES],
    pub poses: &'a [u8],
}
fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}
fn floats(bytes: &[u8]) -> impl Iterator<Item = f32> + '_ {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| f32::from_bits(word(w)))
}
impl<'a> Scene<'a> {
    pub fn decode(mut data: &'a [u8]) -> Option<Self> {
        let header = data.split_off(..20)?;
        if &header[..4] != b"CC02" {
            return None;
        }
        let [groups, nv, ni, ns] = [4, 8, 12, 16].map(|i| word(&header[i..]));
        if groups == 0 || groups > 65536 {
            return None;
        }
        let mut draws = Vec::with_capacity(groups as usize);
        let mut base = 0u32;
        for _ in 0..groups {
            let b = data.split_off(..16)?;
            let [first, n, count, layer] = [0, 4, 8, 12].map(|i| word(&b[i..]));
            let end = first.checked_add(n)?;
            let next = base.checked_add(count)?;
            if n == 0 || n % 3 != 0 || end > ni || count == 0 || next > ns || layer > 2 {
                return None;
            }
            draws.push(Draw {
                indices: first..end,
                instances: base..next,
                layer,
            });
            base = next;
        }
        let vertices = data.split_off(..nv as usize * 24)?;
        let indices = data.split_off(..ni as usize * 4)?;
        let instances = data.split_off(..ns as usize * 64)?;
        if base != ns
            || data.len() != FRAMES * POSE
            || indices.as_chunks::<4>().0.iter().any(|b| word(b) >= nv)
            || vertices
                .as_chunks::<24>()
                .0
                .iter()
                .any(|v| !floats(&v[..12]).all(f32::is_finite))
            || !floats(instances).chain(floats(data)).all(f32::is_finite)
            || instances.as_chunks::<64>().0.iter().any(|m| {
                let slot = f32::from_bits(word(&m[60..]));
                !(0.0..=31.0).contains(&slot) || slot.fract() != 0.
            })
        {
            return None;
        }
        let mut rooms = [0; FRAMES];
        for (room, pose) in rooms.iter_mut().zip(data.as_chunks::<POSE>().0) {
            let layer = f32::from_bits(word(&pose[72..]));
            if !matches!(layer, 1.0 | 2.0) || f32::from_bits(word(&pose[64..])) <= 0.0 {
                return None;
            }
            *room = layer as u32;
        }
        Some(Self {
            draws,
            vertices,
            indices,
            instances,
            rooms,
            poses: data,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_geometry_and_pose_bounds() {
        let mut bytes = b"CC02".to_vec();
        for n in [1u32, 1, 3, 1, 0, 3, 1, 0] {
            bytes.extend(n.to_le_bytes());
        }
        let start = 36 + 24 + 12 + 64;
        bytes.resize(start + FRAMES * POSE, 0);
        for (i, p) in bytes[start..]
            .as_chunks_mut::<POSE>()
            .0
            .iter_mut()
            .enumerate()
        {
            p[64..68].copy_from_slice(&1.33f32.to_le_bytes());
            p[72..76].copy_from_slice(&if i < 492 { 1f32 } else { 2f32 }.to_le_bytes());
        }
        let s = Scene::decode(&bytes).unwrap();
        assert_eq!(s.rooms[491], 1);
        assert_eq!(s.rooms[492], 2);
        assert!(Scene::decode(&bytes[..bytes.len() - 1]).is_none());
        bytes[60] = 1;
        assert!(Scene::decode(&bytes).is_none());
        bytes[60] = 0;
        for slot in [32f32, -1., 0.5, f32::NAN] {
            bytes[start - 4..start].copy_from_slice(&slot.to_le_bytes());
            assert!(Scene::decode(&bytes).is_none());
        }
        bytes[start - 4..start].fill(0);
        for field in [64, 72] {
            bytes[start + field..start + field + 4].fill(0);
            assert!(Scene::decode(&bytes).is_none());
            bytes[start + field..start + field + 4].copy_from_slice(&1f32.to_le_bytes());
        }
    }

    #[test]
    fn frame_offsets_do_not_depend_on_submission_order() {
        let mut rooms = [1; FRAMES];
        rooms[492..].fill(2);
        for number in [960, 1, 492, 493, 1] {
            let frame = Frame::lookup(&rooms, number).unwrap();
            assert_eq!(frame.room, if number <= 492 { 1 } else { 2 });
            assert_eq!(frame.offset, ((number - 1) * POSE) as u64);
        }
        for number in [0, 961, usize::MAX] {
            assert!(Frame::lookup(&rooms, number).is_none());
        }
    }
}
