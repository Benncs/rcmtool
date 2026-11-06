// SPDX-License-Identifier: GPL-3.0-or-later

pub mod coordinates;
pub mod ensight_gold;
mod errors;
pub mod grid;
pub mod model;
pub mod utils;
pub use errors::CoreError;

#[cfg(feature = "use_vtk")]
use grid::vtk::{VtkCm, add_celldata_to_vtk};

use cmtool_data::{RawData, RawDataFlux, RawDataScalar};
use model::{CMGeometry, CMModel, Scalar, Vector};
use std::{path::Path, sync::Arc};

use crate::model::BalanceReport;

fn resolve_path(
    root: &impl AsRef<std::path::Path>,
    relative_path: &str,
) -> impl AsRef<std::path::Path> {
    std::path::PathBuf::from(root.as_ref()).join(relative_path)
}

pub enum ExportType {
    EnsightGold,
}

///How a scalar is reduced over a compartment
#[derive(Debug, Clone, Copy)]
pub enum Reduction {
    ///Volume integral, the gas fraction gives the gas volume
    Integral,
    ///Volume weighted mean, the integral divided by the volume it is taken over
    Mean,
}

///Divides each compartment integral by its volume
fn divide_by_volume(scalar_data: &mut RawDataScalar, volume: &[f64]) {
    ///Below it a compartment holds no phase and its mean is 0
    const MIN_PHASE_VOLUME: f64 = 1e-15;
    scalar_data
        .values
        .iter_mut()
        .zip(volume)
        .for_each(|(s, v)| {
            s.value = if *v > MIN_PHASE_VOLUME {
                s.value / v
            } else {
                0.
            };
        });
}

// trait GeometryInfo {}

// trait CfdCase {
//     fn get_root(&self) -> String;
//     fn get_geometry_relative_path(&self) -> String;
// }

pub struct CMHandle {
    model: Arc<model::CMModel>,
    ///Knobs of the balancing pass, the caller may replace them before generating
    balance: model::BalanceSettings,
    _root_result: String, //TODO EITHER USE IT OR REMOVE
    eg_geometry: Arc<ensight_gold::Geometry>,
    cm_geometry: Arc<CMGeometry>,
}

impl CMHandle {
    ///Replaces the balancing knobs used when a flow map is generated
    pub fn set_balance_settings(&mut self, settings: model::BalanceSettings) {
        self.balance = settings;
    }

    pub fn balance_settings(&self) -> &model::BalanceSettings {
        &self.balance
    }

    pub fn grid(&self) -> &dyn crate::grid::CompartmentMesh {
        self.model.grid()
    }

    pub fn init(
        n_div: [usize; 3],
        root: &str,
        geometry_filename: &str,
        _meshtype: grid::MeshType,
    ) -> Result<Self, CoreError> {
        let fullpath = format!("{}/{}", root, geometry_filename);

        let eg_geometry = Arc::new(ensight_gold::Geometry::new(Path::new(&fullpath))?);

        println!("{}", eg_geometry);

        let cm_geometry = Arc::new(CMGeometry::init(
            n_div,
            eg_geometry.clone(),
            grid::MeshType::Cylindrical,
        ));

        Ok(Self {
            model: Arc::new(CMModel::init(cm_geometry.clone())?),
            balance: Default::default(),
            _root_result: String::from("./test"),
            eg_geometry,
            cm_geometry,
        })
    }

    pub fn dump_volume(&self) {
        self.model.compartments_volumes();

        todo!()
    }

    pub fn dump_all(
        &self,
        root_export: impl AsRef<std::path::Path>,
        root_input: impl AsRef<std::path::Path>,
        vars: &[ensight_gold::case::VariableInfo],
    ) -> Result<(), CoreError> {
        std::fs::create_dir_all(&root_export)?;

        //Scalars and vectors are dumped independently, only the scalars are kept for the vtk export
        let mut rs = Vec::with_capacity(vars.len());

        for v in vars.iter() {
            match v.get_type() {
                ensight_gold::case::VariableType::Scalar => {
                    let sc = self.dump_scalar(
                        resolve_path(&root_export, &v.name),
                        resolve_path(&root_input, &v.filepath),
                        Reduction::Integral,
                    )?;
                    rs.push((sc, v.name.clone()));
                }
                ensight_gold::case::VariableType::Vector => {
                    self.dump_vector(
                        resolve_path(&root_export, &v.name),
                        resolve_path(&root_input, &v.filepath),
                    )?;
                }
            }
        }

        #[cfg(feature = "use_vtk")]
        self.export_vtk(
            format!("{}/cma_case.vtu", root_export.as_ref().display()),
            rs,
        )?;

        Ok(())
    }

    pub fn get_scalar(&self, path: impl AsRef<std::path::Path>) -> Result<Scalar, CoreError> {
        Self::s_get_scalar(path, self.eg_geometry.clone(), self.cm_geometry.clone())
    }

    fn s_get_scalar(
        path: impl AsRef<std::path::Path>,
        eg_geometry: Arc<ensight_gold::Geometry>,
        cm_geometry: Arc<CMGeometry>,
    ) -> Result<Scalar, CoreError> {
        let s = ensight_gold::scalar::ScalarField::init(eg_geometry.clone(), path)?;
        Ok(Scalar::new(s, &cm_geometry, &eg_geometry))
    }

    fn ts_dump_scalar(
        res_name: impl AsRef<std::path::Path>,
        path: impl AsRef<std::path::Path>,
        eg_geometry: Arc<ensight_gold::Geometry>,
        cm_geometry: Arc<CMGeometry>,
        model: Arc<model::CMModel>,
        reduction: Reduction,
    ) -> Result<RawDataScalar, CoreError> {
        let scalar = Self::s_get_scalar(path, eg_geometry, cm_geometry)?;

        let mut scalar_data = model.export_volume_integral_per_zone(scalar)?;
        if let Reduction::Mean = reduction {
            divide_by_volume(&mut scalar_data, &model.get_real_volume());
        }

        scalar_data.write_raw(&format!("{}.raw", res_name.as_ref().to_str().unwrap()))?;

        Ok(scalar_data)
    }

    pub fn dump_scalar(
        &self,
        res_name: impl AsRef<std::path::Path>,
        path: impl AsRef<std::path::Path>,
        reduction: Reduction,
    ) -> Result<RawDataScalar, CoreError> {
        Self::ts_dump_scalar(
            res_name,
            path,
            self.eg_geometry.clone(),
            self.cm_geometry.clone(),
            self.model.clone(),
            reduction,
        )
    }

    ///Writes inlet and outlet in `root`
    pub fn dump_phase_info(
        &self,
        root: impl AsRef<std::path::Path>,
        report: BalanceReport,
    ) -> Result<(String, String), CoreError> {
        let n_zone = self.real_volume().len();
        let name_i = String::from("inletG.raw");
        let name_o = String::from("outletG.raw");
        for (boundary, file) in [(&report.inlet, &name_i), (&report.outlet, &name_o)] {
            let mut dense = vec![0.; n_zone];
            boundary.iter().for_each(|&(zone, f)| dense[zone] = f);
            let path = root.as_ref().join(file);
            RawDataScalar::from(dense.as_slice()).write_raw(path.to_str().unwrap())?;
        }
        Ok((name_i, name_o))
    }

    ///Integrates a scalar over each compartment, weighting every element by `phase_fraction`
    ///first, so a field carried by one phase is integrated over the volume that phase occupies.
    ///Scaling the compartment integral afterwards is not the same number unless the field and
    ///the fraction are uncorrelated inside the compartment.
    ///The mean is taken over the volume of the phase, the integral of `phase_fraction`
    pub fn dump_scalar_fraction(
        &self,
        res_name: impl AsRef<std::path::Path>,
        path: impl AsRef<std::path::Path>,
        phase_fraction: Scalar,
        reduction: Reduction,
    ) -> Result<RawDataScalar, CoreError> {
        let scalar = self.get_scalar(path)?.element_wise(&phase_fraction)?;
        let mut scalar_data = self.model.export_volume_integral_per_zone(scalar)?;
        if let Reduction::Mean = reduction {
            let phase_volume = self.model.export_volume_integral_per_zone(phase_fraction)?;
            // scalar_data = scalar_data.element_wise_divide(&phase_volume)?;
            let phase_volume: Vec<f64> = phase_volume.values.iter().map(|v| v.value).collect();
            divide_by_volume(&mut scalar_data, &phase_volume);
        }

        scalar_data.write_raw(&format!("{}.raw", res_name.as_ref().to_str().unwrap()))?;

        Ok(scalar_data)
    }

    pub fn dump_real_volume(&self, res_name: impl AsRef<std::path::Path>) -> Result<(), CoreError> {
        let volumes = self.model.get_real_volume();

        //Check no empty compartment is written
        if let Some(compartment_id) = volumes.iter().position(|&v| v == 0.) {
            return Err(CoreError::EmptyCompartment(compartment_id));
        }

        let volumes_data: RawDataScalar = volumes.into();

        volumes_data.write_raw(&format!("{}.raw", res_name.as_ref().to_str().unwrap()))?;

        Ok(())
    }

    pub fn dump_vector_phase_fraction(
        &self,
        res_name: impl AsRef<std::path::Path>,
        path: impl AsRef<std::path::Path>,
        phase_fraction: Scalar,
        phase: Option<model::OpenPhase>,
    ) -> Result<Option<model::BalanceReport>, CoreError> {
        let v = ensight_gold::vectors::VectorField::init(self.eg_geometry.clone(), path)?;
        let vector =
            Vector::new(v, &self.cm_geometry, &self.eg_geometry).scale_by(phase_fraction)?;

        let (flow_data, opt_report) =
            self.model
                .compute_flux_between_compartments(vector, &self.balance, phase)?;

        flow_data.write_raw(&format!("{}.raw", res_name.as_ref().to_str().unwrap()))?;

        Ok(opt_report)
    }

    pub fn dump_vector_raw(
        &self,
        res_name: impl AsRef<std::path::Path>,
        vector: Vector,
    ) -> Result<(), CoreError> {
        let (flow_data, _) =
            self.model
                .compute_flux_between_compartments(vector, &self.balance, None)?;

        flow_data.write_raw(&format!("{}.raw", res_name.as_ref().to_str().unwrap()))?;
        Ok(())
    }

    pub fn dump_vector(
        &self,
        res_name: impl AsRef<std::path::Path>,
        path: impl AsRef<std::path::Path>,
    ) -> Result<(), CoreError> {
        let v = ensight_gold::vectors::VectorField::init(self.eg_geometry.clone(), path)?;
        let vector = Vector::new(v, &self.cm_geometry, &self.eg_geometry);
        let (flow_data, _) =
            self.model
                .compute_flux_between_compartments(vector, &self.balance, None)?;

        flow_data.write_raw(&format!("{}.raw", res_name.as_ref().to_str().unwrap()))?;
        Ok(())
    }

    pub fn vector_from_scalar(
        &self,
        path_i: impl AsRef<std::path::Path>,
        path_j: impl AsRef<std::path::Path>,
        path_k: impl AsRef<std::path::Path>,
    ) -> Result<Vector, CoreError> {
        let s = ensight_gold::scalar::ScalarField::init(self.eg_geometry.clone(), path_i)?;
        let sj = ensight_gold::scalar::ScalarField::init(self.eg_geometry.clone(), path_j)?;
        let sk = ensight_gold::scalar::ScalarField::init(self.eg_geometry.clone(), path_k)?;
        Vector::from_scalar([s, sj, sk], &self.cm_geometry, &self.eg_geometry)
    }

    ///Volume of each compartment, as covered by the mesh
    pub fn real_volume(&self) -> Vec<f64> {
        self.model.get_real_volume()
    }

    ///Flow map out of the three components of a velocity, optionally scaled by the volume
    ///fraction of its phase: a phase only carries its own share of the flow
    pub fn dump_vector_from_scalar(
        &self,
        res_name: impl AsRef<std::path::Path>,
        path_i: impl AsRef<std::path::Path>,
        path_j: impl AsRef<std::path::Path>,
        path_k: impl AsRef<std::path::Path>,
        phase_fraction: Option<Scalar>,
        phase: Option<model::OpenPhase>,
    ) -> Result<(RawDataFlux, Option<model::BalanceReport>), CoreError> {
        let vector = self.vector_from_scalar(path_i, path_j, path_k)?;
        let vector = match phase_fraction {
            Some(fraction) => vector.scale_by(fraction)?,
            None => vector,
        };
        let (flow_data, report) =
            self.model
                .compute_flux_between_compartments(vector, &self.balance, phase)?;

        flow_data.write_raw(&format!("{}.raw", res_name.as_ref().to_str().unwrap()))?;
        Ok((flow_data, report))
    }

    pub fn export_geometry_compartments(&self) {
        todo!()
    }

    // #[cfg(feature = "use_vtk")]
    // pub fn write_vtk(&self, path: impl AsRef<std::path::Path>) -> Result<(), CoreError> {
    //     let mesh = self.cm_geometry.get_grid().unwrap();
    //     let p = path.as_ref().to_str().unwrap();
    //     let mut vtk = mesh.get_vtk(p)?;

    //     let volumes_data = self.model.get_real_volume();

    //     let volumes_data_array = vtkio::model::DataArray::scalars("real_volume", 1);

    //     let volumes_data_array = volumes_data_array.with_vec(volumes_data);

    //     add_celldata_to_vtk(
    //         &mut vtk,
    //         vtkio::model::Attribute::DataArray(volumes_data_array),
    //     );

    //     let mut vtk_bytes = Vec::<u8>::new();
    //     vtk.write_xml(&mut vtk_bytes).unwrap();
    //     std::fs::write(path, vtk_bytes).unwrap();

    //     Ok(())
    // }

    #[cfg(feature = "use_vtk")]
    pub fn export_vtk(
        &self,
        path: impl AsRef<std::path::Path>,
        sc: Vec<(RawDataScalar, String)>,
    ) -> Result<(), CoreError> {
        let mesh = self.cm_geometry.get_grid().unwrap();
        let p = path.as_ref().to_str().unwrap();
        let mut vtk = mesh.get_vtk(p)?;
        let non_empty_compartments = &self.model.c_info.non_empty_compartments;

        let mut add_cell = |name: &str, data: Vec<f64>| {
            //Empty compartments are zero
            let mut grid_data = vec![0.; mesh.number_cell()];
            for (&compartment_id, value) in non_empty_compartments.iter().zip(data) {
                grid_data[compartment_id] = value;
            }
            let data_array = vtkio::model::DataArray::scalars(name, 1);
            let data_array = data_array.with_vec(grid_data);
            add_celldata_to_vtk(&mut vtk, vtkio::model::Attribute::DataArray(data_array));
        };

        sc.iter().for_each(|(r, n)| {
            let ve: Vec<f64> = r.values.iter().map(|i| i.value).collect();
            add_cell(n, ve)
        });

        let volumes_data = self.model.get_real_volume();
        add_cell("real_volume", volumes_data);

        let mut vtk_bytes = Vec::<u8>::new();
        vtk.write_xml(&mut vtk_bytes).unwrap();
        std::fs::write(path, vtk_bytes).unwrap();

        Ok(())
    }
}

#[cfg(test)]
mod test {
    use super::*;

    ///An unreadable geometry
    #[test]
    fn test_init_reports_unreadable_geometry() {
        let error = match CMHandle::init(
            [1, 1, 1],
            "/nonexistent",
            "geometry.geo",
            grid::MeshType::Cylindrical,
        ) {
            Ok(_) => panic!("a missing geometry must not build a handle"),
            Err(error) => error,
        };

        assert!(matches!(error, CoreError::IO(_)), "{}", error);
    }
}
