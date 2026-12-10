//! GPU memory estimate of the open project (see `robust::estimate_bytes`).

use super::Engine;

impl Engine {
    /// Estimated GPU bytes in use: the paint layers at the current resolution, composite
    /// targets, bakes and the undo budget. An estimate, not a measurement.
    pub fn gpu_memory_estimate(&self) -> u64 {
        self.gpu_memory_estimate_at(self.res)
    }

    /// The same estimate if the project were at `res`×`res`.
    pub fn gpu_memory_estimate_at(&self, res: u32) -> u64 {
        crate::robust::estimate_bytes(res, self.layers.len(), self.undo_budget)
    }
}
