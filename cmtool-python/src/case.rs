// SPDX-License-Identifier: GPL-3.0-or-later

use cmtool_data::CMCaseWriter;
use pyo3::prelude::*;

use crate::PythonError;

//Use C compartible enum because Enum-Struct not supported by PyO3
// #[pyclass(name = "CMExportType")]
#[pyclass(from_py_object, name = "CMExportType")]
#[derive(Clone, Copy)]
pub enum CMExportTypeWrapper {
    LiquidFlow,
    GasFlow,
    GasVolume,
    LiquidVolume,
    EnergyDissipation,
    Kla,
    Other,
    LiquidInlet,
    LiquidOutlet,
    GasInlet,
    GasOutlet,
}

impl From<CMExportTypeWrapper> for cmtool_data::CMExportType {
    fn from(value: CMExportTypeWrapper) -> Self {
        use cmtool_data::PhaseCM::{Gas, Liquid};
        match value {
            CMExportTypeWrapper::LiquidFlow => Self::Flow(Liquid),
            CMExportTypeWrapper::GasFlow => Self::Flow(Gas),
            CMExportTypeWrapper::LiquidVolume => Self::Volume(Liquid),
            CMExportTypeWrapper::GasVolume => Self::Volume(Gas),
            CMExportTypeWrapper::EnergyDissipation => Self::EnergyDissipation,
            CMExportTypeWrapper::Kla => Self::Kla,
            CMExportTypeWrapper::Other => Self::Other("Unnamed".to_string()),
            CMExportTypeWrapper::LiquidInlet => Self::Inlet(Liquid),
            CMExportTypeWrapper::LiquidOutlet => Self::Outlet(Liquid),
            CMExportTypeWrapper::GasInlet => Self::Inlet(Gas),
            CMExportTypeWrapper::GasOutlet => Self::Outlet(Gas),
        }
    }
}

// #[pyclass(name = "CMCase")]
#[pyclass(from_py_object, name = "CMCase")]
#[derive(Clone)]
pub struct CMCaseWrapper(cmtool_data::CMCase);

#[pymethods]
impl CMCaseWrapper {
    pub fn add(&mut self, stype: CMExportTypeWrapper, relative_path: &str) {
        self.0.add(stype, relative_path);
    }

    pub fn write(&self, _py: Python<'_>, path: &str) -> PyResult<()> {
        let p = std::path::Path::new(path);
        let c = self.0.clone();
        cmtool_data::CMCaseJson::write_case(c, p).map_err(PythonError::from)?;
        Ok(())
    }
    pub fn resolve(&self, root: &str, stype: CMExportTypeWrapper) -> Option<Vec<String>> {
        self.0.resolve_all(root, stype)
    }

    #[getter]
    pub fn n_div(&self) -> [u32; 3] {
        self.0.n_div
    }

    ///Gas inlet compartments with their flow, None for a closed gas phase
    pub fn get_inlet_gas(&self, root: &str) -> Option<Vec<(usize, f64)>> {
        self.0.get_inlet(root, cmtool_data::PhaseCM::Gas)
    }

    ///Gas outlet compartments with their flow, None for a closed gas phase
    pub fn get_outlet_gas(&self, root: &str) -> Option<Vec<(usize, f64)>> {
        self.0.get_outlet(root, cmtool_data::PhaseCM::Gas)
    }
}

#[pyfunction]
pub fn make_cm_case(
    _py: Python<'_>,
    n_div: [u32; 3],
    time_per_flow_map: f64,
    description: Option<String>,
    recursive: bool,
) -> CMCaseWrapper {
    CMCaseWrapper(cmtool_data::CMCase::new(
        n_div,
        time_per_flow_map,
        description,
        recursive,
    ))
}

fn read_cm_case_gen(path: &str) -> PyResult<CMCaseWrapper> {
    let p = std::path::Path::new(path);
    let ejson = cmtool_data::read_case(p);
    let c = ejson.map_err(PythonError::from)?;
    Ok(CMCaseWrapper(c))
}

#[pyfunction]
pub fn read_cm_case(_py: Python<'_>, path: &str) -> PyResult<CMCaseWrapper> {
    read_cm_case_gen(path)
}
