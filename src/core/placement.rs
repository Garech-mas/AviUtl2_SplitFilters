use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRange {
    pub start: usize,
    pub end: usize,
}

pub fn overlaps(left: FrameRange, right: FrameRange) -> bool {
    left.start <= right.end && right.start <= left.end
}

pub fn first_free_layer(
    start_layer: usize,
    target: FrameRange,
    occupied: impl IntoIterator<Item = (usize, FrameRange)>,
) -> Option<usize> {
    // 対象範囲と重なるレイヤーだけを「塞がっている」とみなす。
    // 以前は候補レイヤーごとに全占有リストを走査していた（O(候補数 × 占有数)）。
    // また、占有レイヤーがすべて start_layer より上にあると探索範囲が空になり
    // 空きがあるのに None を返す場合があったため、下限は start_layer で固定する。
    let mut blocked = HashSet::new();
    let mut last_occupied_layer = start_layer;
    for (layer, range) in occupied {
        last_occupied_layer = last_occupied_layer.max(layer);
        if overlaps(range, target) {
            blocked.insert(layer);
        }
    }
    (start_layer..=last_occupied_layer.saturating_add(1))
        .find(|layer| !blocked.contains(layer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touching_endpoint_frames_overlap_and_search_continues_downward() {
        let layer = first_free_layer(
            1,
            FrameRange { start: 10, end: 20 },
            [
                (1, FrameRange { start: 20, end: 30 }),
                (2, FrameRange { start: 0, end: 15 }),
            ],
        );
        assert_eq!(layer, Some(3));
    }

    #[test]
    fn non_overlapping_objects_do_not_block_their_layer() {
        let layer = first_free_layer(
            1,
            FrameRange { start: 10, end: 20 },
            [(1, FrameRange { start: 21, end: 30 })],
        );
        assert_eq!(layer, Some(1));
    }

    #[test]
    fn empty_timeline_uses_the_start_layer() {
        let layer = first_free_layer(4, FrameRange { start: 0, end: 9 }, []);
        assert_eq!(layer, Some(4));
    }
}
