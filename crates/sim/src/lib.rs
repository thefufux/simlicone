//! Simulation GPU de l'écoulement du silicone.

mod gpu;
mod solver;

pub use gpu::Gpu;
pub use solver::{PER_CELL, Particle, Solver, SolverConfig, fill};

pub mod film;
pub mod pour;
pub mod recipe;
pub mod surface;
