//! `cave-home-history` — the time-series **history processing engine** for
//! cave-home (ADR-023).
//!
//! This crate is the analytics brain over the household's sensor history: it
//! downsamples raw samples into chart-ready buckets, computes window statistics
//! (including the time-weighted average a thermostat history should report),
//! decides retention/roll-up as data ages, decimates long series for plotting,
//! detects gaps where a sensor went quiet, tracks how long things were *on* or
//! *home*, and phrases all of it in grandma-friendly EN / DE / TR.
//!
//! # The calculation
//!
//! The first part depends on nothing but the standard library. Everything in
//! it operates on **in-memory slices** with **caller-supplied timestamps and
//! "now"**: no clock, no network, no storage.
//!
//! - [`sample`] — the [`Sample`] / [`Series`] model and [`SeriesKey`].
//! - [`aggregate`] — fixed-window downsampling with mean / min / max / sum /
//!   count / first / last / median / p95, skipping empty buckets.
//! - [`stats`] — min/max/mean/stddev/sum, trapezoidal area under the curve, the
//!   time-weighted mean and rate-of-change, and gap detection.
//! - [`retention`] — a retention ladder that classifies each sample as
//!   keep-raw / roll-up / evict as a function of "now".
//! - [`decimate`] — LTTB and min/max-per-bucket decimation for charts.
//! - [`state_history`] — typed (on/off, home/away) state timelines with
//!   duration-in-state.
//! - [`label`] — localised chart phrasing (Charter §6.3, ADR-007).
//!
//! # The history of the home
//!
//! - `store` (feature `store`) — what has happened, on the disk, through
//!   restarts and power cuts, and the questions about it.
//! - `recorder` (feature `recorder`) — the task that hears of every change in
//!   the running home of cave-home-hub and writes it down.
//!
//! Both features are on unless a crate turns them off
//! (`default-features = false`), which leaves the calculation.
//!
//! # Example
//!
//! ```
//! use cave_home_history::{Sample, Series, Aggregator, downsample, summarize, Lang, average};
//!
//! // A handful of temperature readings (epoch seconds, °C).
//! let series = Series::sorted(vec![
//!     Sample::new(0, 20.0).unwrap(),
//!     Sample::new(30, 22.0).unwrap(),
//!     Sample::new(90, 21.0).unwrap(),
//! ]);
//!
//! // Downsample into 1-minute buckets, averaging each.
//! let perminute = downsample(&series, 60, Aggregator::Mean);
//! assert_eq!(perminute.len(), 2); // bucket [0,60) and [60,120)
//!
//! // Summarize the window and phrase it for the household.
//! let summary = summarize(&series).unwrap();
//! let caption = average(Lang::En, "today", summary.mean, "°");
//! assert_eq!(caption, "Average today: 21°");
//! ```

pub mod aggregate;
pub mod decimate;
pub mod label;
mod num;
#[cfg(feature = "recorder")]
pub mod recorder;
pub mod retention;
pub mod sample;
pub mod state_history;
pub mod stats;
#[cfg(feature = "store")]
pub mod store;

pub use aggregate::{Aggregator, bucket_start, downsample};
pub use decimate::{lttb, min_max};
pub use label::{Lang, average, humanize_duration, no_data, time_in_state, time_in_state_units};
pub use retention::{Disposition, Partitioned, RetentionPolicy, Tier};
pub use sample::{Sample, SampleError, Series, SeriesKey, TimeUnit};
pub use state_history::{StateSample, StateTimeline};
pub use stats::{Gap, Summary, find_gaps, integral, rate_of_change, summarize, time_weighted_mean};
