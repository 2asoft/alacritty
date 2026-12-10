use std::collections::HashMap;
use std::num::NonZeroU32;

use crate::index::{Line, Point};

use super::{GraphicsError, ImageHandle, PixelBuffer};

pub const MAX_PLACEMENTS_PER_BUFFER: usize = 65_536;
pub const MAX_RELATIVE_PLACEMENT_DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PlacementHandle(pub(crate) u64);

#[derive(Debug)]
pub(crate) struct PlacementInsert {
    pub handle: PlacementHandle,
    pub orphaned_relative_images: Vec<ImageHandle>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlacementSpec {
    pub placement_id: Option<u32>,
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: Option<u32>,
    pub source_height: Option<u32>,
    pub x_offset: u32,
    pub y_offset: u32,
    pub columns: Option<u32>,
    pub rows: Option<u32>,
    pub cell_span: (u32, u32),
    pub z_index: i32,
    pub virtual_placement: bool,
    pub parent_image_id: Option<u32>,
    pub parent_placement_id: Option<u32>,
    pub horizontal_cells: i32,
    pub vertical_cells: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RelativePlacement {
    pub parent: PlacementHandle,
    pub horizontal_cells: i32,
    pub vertical_cells: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Placement {
    pub(crate) handle: PlacementHandle,
    pub(crate) image: ImageHandle,
    pub(crate) image_id: Option<NonZeroU32>,
    pub(crate) placement_id: Option<NonZeroU32>,
    pub(crate) anchor: Point,
    pub(crate) source_x: u32,
    pub(crate) source_y: u32,
    pub(crate) source_width: Option<u32>,
    pub(crate) source_height: Option<u32>,
    pub(crate) x_offset: u32,
    pub(crate) y_offset: u32,
    pub(crate) columns: Option<u32>,
    pub(crate) rows: Option<u32>,
    pub(crate) cell_span: (u32, u32),
    pub(crate) z_index: i32,
    pub(crate) virtual_placement: bool,
    pub(crate) relative: Option<RelativePlacement>,
    pub(crate) clip_region: Option<(Line, Line)>,
    pub(crate) creation_serial: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedPlacement {
    pub line: Line,
    pub column: i32,
    pub clip_region: Option<(Line, Line)>,
}

/// Resolved image placement snapshot consumed by the renderer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderableGraphic {
    /// Process-unique handle for GPU texture cache keying.
    pub image: ImageHandle,
    /// Active frame straight-alpha RGBA8 pixels.
    pub pixels: PixelBuffer,
    /// Grid line anchor of the placement top edge.
    pub line: Line,
    /// Grid column anchor of the placement left edge; may be negative for relative placements.
    pub column: i32,
    /// Source crop left edge in pixels.
    pub source_x: u32,
    /// Source crop top edge in pixels.
    pub source_y: u32,
    /// Optional source crop width in pixels; `None` extends to the right image edge.
    pub source_width: Option<u32>,
    /// Optional source crop height in pixels; `None` extends to the bottom image edge.
    pub source_height: Option<u32>,
    /// Horizontal sub-cell pixel offset from the anchor cell origin.
    pub x_offset: u32,
    /// Vertical sub-cell pixel offset from the anchor cell origin.
    pub y_offset: u32,
    /// Requested destination span in columns; `None` infers from source or rows.
    pub columns: Option<u32>,
    /// Requested destination span in rows; `None` infers from source or columns.
    pub rows: Option<u32>,
    /// Signed protocol z-index determining render stratum and back-to-front order.
    pub z_index: i32,
    /// External protocol image ID, or zero for anonymous images.
    pub image_id: u32,
    /// Monotonic visible-content revision for GPU texture cache invalidation.
    pub content_generation: u64,
    /// Monotonic creation tiebreaker for equal z-index and image ID ordering.
    pub creation_serial: u64,
    /// Optional vertical scroll-margin clip bounds as `[start, end)` grid lines.
    pub clip_region: Option<(Line, Line)>,
}

impl Placement {
    #[cfg(test)]
    pub fn anchor(&self) -> Point {
        self.anchor
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Placements {
    entries: HashMap<PlacementHandle, Placement>,
    named: HashMap<(NonZeroU32, NonZeroU32), PlacementHandle>,
    next_handle: u64,
    serial: u64,
}

impl Placements {
    pub fn values(&self) -> impl Iterator<Item = &Placement> {
        self.entries.values()
    }

    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut Placement> {
        self.entries.values_mut()
    }

    pub(crate) fn get(&self, handle: PlacementHandle) -> Option<&Placement> {
        self.entries.get(&handle)
    }

    pub fn tracked_anchors(&self) -> Vec<(PlacementHandle, Point)> {
        self.entries
            .values()
            .filter(|placement| !placement.virtual_placement && placement.relative.is_none())
            .map(|placement| (placement.handle, placement.anchor))
            .collect()
    }

    pub fn update_tracked_anchors(
        &mut self,
        anchors: &HashMap<PlacementHandle, Point>,
    ) -> Vec<ImageHandle> {
        let removed: Vec<_> = self
            .entries
            .values_mut()
            .filter(|placement| !placement.virtual_placement && placement.relative.is_none())
            .filter_map(|placement| match anchors.get(&placement.handle) {
                Some(anchor) => {
                    placement.anchor = *anchor;
                    None
                },
                None => Some(placement.handle),
            })
            .collect();
        let mut relative_images = Vec::new();
        for handle in removed {
            relative_images.extend(self.remove(handle));
        }
        relative_images
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.named.clear();
    }

    pub fn resolved_anchor(
        &self,
        placement: &Placement,
        virtual_origin: &impl Fn(PlacementHandle) -> Option<Point>,
    ) -> Option<ResolvedPlacement> {
        let mut root = placement;
        let mut horizontal_cells = 0i32;
        let mut vertical_cells = 0i32;
        let mut depth = 0;
        while let Some(location) = root.relative {
            depth += 1;
            if depth > MAX_RELATIVE_PLACEMENT_DEPTH {
                return None;
            }
            horizontal_cells = horizontal_cells.checked_add(location.horizontal_cells)?;
            vertical_cells = vertical_cells.checked_add(location.vertical_cells)?;
            root = self.entries.get(&location.parent)?;
        }
        let root_anchor =
            if root.virtual_placement { virtual_origin(root.handle)? } else { root.anchor };
        Some(ResolvedPlacement {
            line: Line(root_anchor.line.0.checked_add(vertical_cells)?),
            column: i32::try_from(root_anchor.column.0).ok()?.checked_add(horizontal_cells)?,
            clip_region: root.clip_region,
        })
    }

    pub fn scroll_up(
        &mut self,
        region: &std::ops::Range<Line>,
        lines: usize,
        history_size: usize,
        whole_screen: bool,
    ) -> Vec<ImageHandle> {
        let lines = i32::try_from(lines).unwrap_or(i32::MAX);
        let history_limit = -i64::try_from(history_size).unwrap_or(i64::MAX);
        let creates_history = region.start == Line(0);
        self.retain(|placement| {
            if placement.virtual_placement || placement.relative.is_some() {
                return true;
            }
            let bottom = i64::from(placement.anchor.line.0) + i64::from(placement.cell_span.1);
            let contained =
                placement.anchor.line >= region.start && bottom <= i64::from(region.end.0);
            let clipped_to_region = placement.clip_region == Some((region.start, region.end));
            if if whole_screen {
                placement.anchor.line >= region.end
            } else {
                !contained && !clipped_to_region
            } {
                return true;
            }
            placement.anchor.line = Line(placement.anchor.line.0.saturating_sub(lines));
            if !whole_screen {
                placement.clip_region = Some((region.start, region.end));
            }
            if creates_history {
                i64::from(placement.anchor.line.0) >= history_limit
            } else {
                i64::from(placement.anchor.line.0) + i64::from(placement.cell_span.1)
                    > i64::from(region.start.0)
            }
        })
    }

    pub fn scroll_down(
        &mut self,
        region: &std::ops::Range<Line>,
        lines: usize,
        whole_screen: bool,
    ) -> Vec<ImageHandle> {
        let lines = i32::try_from(lines).unwrap_or(i32::MAX);
        self.retain(|placement| {
            if placement.virtual_placement || placement.relative.is_some() {
                return true;
            }
            let bottom = i64::from(placement.anchor.line.0) + i64::from(placement.cell_span.1);
            let contained =
                placement.anchor.line >= region.start && bottom <= i64::from(region.end.0);
            let clipped_to_region = placement.clip_region == Some((region.start, region.end));
            if !contained && !clipped_to_region {
                return true;
            }
            placement.anchor.line = Line(placement.anchor.line.0.saturating_add(lines));
            if !whole_screen {
                placement.clip_region = Some((region.start, region.end));
            }
            placement.anchor.line < region.end
        })
    }

    pub fn remove_matching(
        &mut self,
        mut matches: impl FnMut(&Placement) -> bool,
    ) -> (Vec<ImageHandle>, Vec<ImageHandle>) {
        let handles: Vec<_> = self
            .entries
            .values()
            .filter(|placement| matches(placement))
            .map(|placement| placement.handle)
            .collect();
        let mut selected_images = Vec::with_capacity(handles.len());
        let mut relative_images = Vec::new();
        for handle in handles {
            if let Some(placement) = self.entries.get(&handle) {
                selected_images.push(placement.image);
            }
            relative_images.extend(self.remove(handle));
        }
        (selected_images, relative_images)
    }

    pub fn image_is_placed(&self, image: ImageHandle) -> bool {
        self.entries.values().any(|placement| placement.image == image)
    }

    pub fn image_is_visible(
        &self,
        image: ImageHandle,
        visible_lines: &std::ops::Range<Line>,
    ) -> bool {
        self.entries.values().filter(|placement| placement.image == image).any(|placement| {
            if placement.virtual_placement {
                return true;
            }
            let Some(location) = self.resolved_anchor(placement, &|_| None) else {
                return true;
            };
            location.line < visible_lines.end
                && i64::from(location.line.0) + i64::from(placement.cell_span.1)
                    > i64::from(visible_lines.start.0)
        })
    }

    pub fn remove_image(&mut self, image: ImageHandle) -> Vec<ImageHandle> {
        let handles: Vec<_> = self
            .entries
            .values()
            .filter(|placement| placement.image == image)
            .map(|placement| placement.handle)
            .collect();
        let mut relative_images = Vec::new();
        for handle in handles {
            relative_images.extend(self.remove(handle));
        }
        relative_images
    }

    pub fn insert(
        &mut self,
        image: ImageHandle,
        image_id: Option<NonZeroU32>,
        spec: PlacementSpec,
        anchor: Point,
    ) -> Result<PlacementInsert, GraphicsError> {
        let placement_id = NonZeroU32::new(spec.placement_id.unwrap_or(0));
        let named = image_id.zip(placement_id);
        let replaced = named.and_then(|key| self.named.get(&key).copied());
        let parent_image = NonZeroU32::new(spec.parent_image_id.unwrap_or(0));
        let parent_placement = NonZeroU32::new(spec.parent_placement_id.unwrap_or(0));
        let relative = match parent_image {
            None if parent_placement.is_none() => None,
            Some(parent_image) => {
                if spec.virtual_placement {
                    return Err(GraphicsError::Invalid);
                }
                let parent = match parent_placement {
                    Some(parent_placement) => {
                        self.named.get(&(parent_image, parent_placement)).copied()
                    },
                    None => self
                        .entries
                        .values()
                        .filter(|placement| placement.image_id == Some(parent_image))
                        .min_by_key(|placement| {
                            (
                                placement.placement_id.map_or(0, NonZeroU32::get),
                                placement.creation_serial,
                            )
                        })
                        .map(|placement| placement.handle),
                }
                .ok_or(GraphicsError::NoParent)?;
                if Some(parent) == replaced {
                    return Err(GraphicsError::Cycle);
                }
                let mut ancestor = Some(parent);
                let mut depth = 0;
                while let Some(handle) = ancestor {
                    if Some(handle) == replaced {
                        return Err(GraphicsError::Cycle);
                    }
                    depth += 1;
                    if depth > MAX_RELATIVE_PLACEMENT_DEPTH {
                        return Err(GraphicsError::TooDeep);
                    }
                    ancestor = self
                        .entries
                        .get(&handle)
                        .and_then(|placement| placement.relative.map(|relative| relative.parent));
                }
                Some(RelativePlacement {
                    parent,
                    horizontal_cells: spec.horizontal_cells,
                    vertical_cells: spec.vertical_cells,
                })
            },
            None => return Err(GraphicsError::Invalid),
        };
        if replaced.is_none() && self.entries.len() == MAX_PLACEMENTS_PER_BUFFER {
            return Err(GraphicsError::NoSpace);
        }
        let orphaned_relative_images = replaced.map_or_else(Vec::new, |handle| self.remove(handle));

        let handle = PlacementHandle(self.next_handle);
        self.next_handle = self.next_handle.checked_add(1).ok_or(GraphicsError::TooLarge)?;
        self.serial = self.serial.checked_add(1).ok_or(GraphicsError::TooLarge)?;
        let placement = Placement {
            handle,
            image,
            image_id,
            placement_id,
            anchor,
            source_x: spec.source_x,
            source_y: spec.source_y,
            source_width: NonZeroU32::new(spec.source_width.unwrap_or(0)).map(NonZeroU32::get),
            source_height: NonZeroU32::new(spec.source_height.unwrap_or(0)).map(NonZeroU32::get),
            x_offset: spec.x_offset,
            y_offset: spec.y_offset,
            columns: spec.columns.filter(|columns| *columns != 0),
            rows: spec.rows.filter(|rows| *rows != 0),
            cell_span: spec.cell_span,
            z_index: spec.z_index,
            virtual_placement: spec.virtual_placement,
            relative,
            clip_region: None,
            creation_serial: self.serial,
        };
        self.entries.insert(handle, placement);
        if let Some(key) = named {
            self.named.insert(key, handle);
        }
        Ok(PlacementInsert { handle, orphaned_relative_images })
    }

    fn retain(&mut self, mut keep: impl FnMut(&mut Placement) -> bool) -> Vec<ImageHandle> {
        let removed: Vec<_> = self
            .entries
            .iter_mut()
            .filter_map(|(handle, placement)| (!keep(placement)).then_some(*handle))
            .collect();
        let mut relative_images = Vec::new();
        for handle in removed {
            relative_images.extend(self.remove(handle));
        }
        relative_images
    }

    fn remove(&mut self, handle: PlacementHandle) -> Vec<ImageHandle> {
        let Some(placement) = self.entries.remove(&handle) else {
            return Vec::new();
        };
        if let Some(key) = placement.image_id.zip(placement.placement_id) {
            self.named.remove(&key);
        }
        let children: Vec<_> = self
            .entries
            .values()
            .filter(|candidate| {
                candidate.relative.is_some_and(|relative| relative.parent == handle)
            })
            .map(|candidate| candidate.handle)
            .collect();
        let mut relative_images = Vec::with_capacity(children.len());
        for child in children {
            if let Some(placement) = self.entries.get(&child) {
                relative_images.push(placement.image);
            }
            relative_images.extend(self.remove(child));
        }
        relative_images
    }
}
