// SPDX-License-Identifier: GPL-3.0-or-later

use thiserror::Error;

#[derive(Error, Debug)]
pub enum ModelError {
    #[error("Cell to cell divergence higher than tolerance: {0}>{1}")]
    CellToCellDivergence(f64, f64),

    #[error("Resulting flow has invalid value ")]
    InvalidFlow,

    #[error("Resulting flow is empty: the velocity field carries no data")]
    EmptyFlow,

    #[error("Open phase has no {0} compartment in the grid")]
    OpenBoundary(&'static str),

    #[error("Open phase lets out {1} but gets {0}")]
    InletOutletMismatch(f64, f64),

    #[error("Compartments off the inlet to outlet path: {0:?}")]
    DisconnectedCompartments(Vec<usize>),
}

#[derive(Error, Debug)]
pub enum CoreError {
    #[error("Cmtool: {0}")]
    Data(#[from] cmtool_data::DataError),

    #[error("Cmtool: {0}")]
    Custom(String),

    #[error("Handle")]
    Handle,

    #[error("Error writing/reading file: {0}")]
    IO(#[from] std::io::Error),

    #[error("Model: {0}")]
    Model(#[from] ModelError),

    #[error("Ensigh Gold export is 'per-node' instead of 'per-element'")]
    EGFormat,

    //FIXME: this should not happen
    #[error("Detected number is not correct {0} {1}")]
    CompartmentDetection(usize, usize),

    //FIXME: this should not happen
    #[error("Detected compartment should be the same as given by user {0} vs {1}")]
    CompartmentDetectionUser(usize, usize),
}
