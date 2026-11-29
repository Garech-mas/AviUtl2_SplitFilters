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
    let occupied = occupied.into_iter().collect::<Vec<_>>();
    let last_occupied_layer = occupied
        .iter()
        .map(|(layer, _)| *layer)
        .max()
        .unwrap_or(start_layer);
    (start_layer..=last_occupied_layer.saturating_add(1)).find(|layer| {
        occupied
            .iter()
            .all(|(occupied_layer, range)| *occupied_layer != *layer || !overlaps(*range, target))
    })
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
}
