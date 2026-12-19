//! GPU pass timing for `RETROTERM_BENCH`, from timestamp queries.
//!
//! One frame is sampled at a time, and its result is read back without
//! blocking, so measuring doesn't slow down the frames being measured.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy)]
pub enum Group {
    Grid,
    Persist,
    Blur,
    Crt,
}

const NAMES: [&str; 4] = ["grid", "persist", "blur", "crt"];
/// Each group resolves to its own aligned slot, so skipped passes (whose
/// queries were never written) can be left out.
const SLOT: u64 = wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT;

pub struct GpuTimer {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    readback: wgpu::Buffer,
    /// Nanoseconds per timestamp tick.
    period: f32,
    /// This frame is being sampled.
    active: bool,
    /// A sample is on its way back from the GPU.
    pending: bool,
    mapped: Arc<AtomicBool>,
    ran: [Cell<bool>; 4],
    totals: [f64; 4],
    samples: u32,
}

impl GpuTimer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let buffer = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: SLOT * NAMES.len() as u64,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(GpuTimer {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("pass times"),
                ty: wgpu::QueryType::Timestamp,
                count: 2 * NAMES.len() as u32,
            }),
            resolved: buffer(
                "pass times",
                wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            ),
            readback: buffer(
                "pass times readback",
                wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            ),
            period: queue.get_timestamp_period(),
            active: false,
            pending: false,
            mapped: Arc::default(),
            ran: Default::default(),
            totals: [0.0; 4],
            samples: 0,
        })
    }

    /// Collect a finished sample and decide whether to time this frame.
    pub fn begin_frame(&mut self, device: &wgpu::Device) {
        let _ = device.poll(wgpu::PollType::Poll);
        if self.pending && self.mapped.swap(false, Ordering::Acquire) {
            if let Ok(data) = self.readback.slice(..).get_mapped_range() {
                for (i, total) in self.totals.iter_mut().enumerate() {
                    if self.ran[i].get() {
                        let at = i * SLOT as usize;
                        let t: [u64; 2] = bytemuck::pod_read_unaligned(&data[at..at + 16]);
                        *total += t[1].saturating_sub(t[0]) as f64 * self.period as f64 / 1e6;
                    }
                }
                self.samples += 1;
            }
            self.readback.unmap();
            self.pending = false;
        }
        self.active = !self.pending;
        if self.active {
            self.ran.iter().for_each(|r| r.set(false));
        }
    }

    /// Timestamps for a pass that is the first and/or last of its group.
    pub fn writes(
        &self,
        group: Group,
        first: bool,
        last: bool,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        if !self.active || !(first || last) {
            return None;
        }
        let i = group as u32;
        self.ran[i as usize].set(true);
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: first.then_some(2 * i),
            end_of_pass_write_index: last.then_some(2 * i + 1),
        })
    }

    pub fn resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        if !self.active {
            return;
        }
        for (i, _) in self.ran.iter().enumerate().filter(|(_, r)| r.get()) {
            let (q, at) = (2 * i as u32, i as u64 * SLOT);
            encoder.resolve_query_set(&self.queries, q..q + 2, &self.resolved, at);
        }
        encoder.copy_buffer_to_buffer(
            &self.resolved,
            0,
            &self.readback,
            0,
            SLOT * NAMES.len() as u64,
        );
    }

    pub fn submitted(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        self.pending = true;
        let mapped = self.mapped.clone();
        self.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                mapped.store(r.is_ok(), Ordering::Release)
            });
    }

    /// Mean time per frame for each group; a skipped pass counts as zero.
    pub fn report(&self) -> String {
        let n = self.samples.max(1) as f64;
        let mut out = format!("gpu ({} samples):", self.samples);
        for (name, total) in NAMES.iter().zip(&self.totals) {
            out += &format!(" {name} {:.3} ms,", total / n);
        }
        out += &format!(" total {:.3} ms", self.totals.iter().sum::<f64>() / n);
        out
    }
}
