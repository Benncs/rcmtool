// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::path::PathBuf;

use crate::CMError;
mod artefact;
pub use artefact::GenerateContract;
mod descriptors;

use cmtool_data::{
    CMCase, CMCaseJson, CMCaseReader, CMExportType, DEFAULT_CASE_FILE_NAME, PhaseCM, RawData,
    RawDataFlux, RawDataScalar, RawFlux, RawPhase,
};
pub use descriptors::{PFRDescription, Reactor0DDescriptor};

const LIQUID_PAIR: (CMExportType, CMExportType) = (
    CMExportType::Flow(PhaseCM::Liquid),
    CMExportType::Volume(PhaseCM::Liquid),
);

const GAS_PAIR: (CMExportType, CMExportType) = (
    CMExportType::Flow(PhaseCM::Gas),
    CMExportType::Volume(PhaseCM::Gas),
);

type PairType = (CMExportType, CMExportType);

const PAIRS: (PairType, PairType) = (LIQUID_PAIR, GAS_PAIR);

//TODO improve and change name
pub struct Generator {
    raw_phase: Vec<RawPhase>,
    ///Case directory of the reactors read from an existing flow map, by reactor id
    existing_case: HashMap<String, PathBuf>,
}

struct Field0D {
    #[allow(unused)]
    name: String,
    #[allow(unused)]
    value: f64,
}
///Create vector of raw phase from raw
fn raw_phase_from_flow_vol(
    flows: Vec<RawDataFlux>,
    vol: Vec<RawDataScalar>,
    phase: PhaseCM,
) -> Vec<RawPhase> {
    flows
        .into_iter()
        .zip(vol)
        .map(move |(f, v)| RawPhase {
            flow: f,
            volume: v,
            identifier: phase,
        })
        .collect()
}

///Neutral gas phase of a liquid-only reactor, so that gas compartment ids stay aligned with
///liquid ones when merging
fn default_gas_phase(n_zone: usize) -> RawPhase {
    let mut volume = RawDataScalar::new(n_zone);
    volume.values.push((1e-9).into());
    RawPhase {
        flow: RawDataFlux::new(n_zone, 1),
        volume,
        identifier: PhaseCM::Gas,
    }
}

///Read the phases of a case directory, gas being None when the case does not declare one
fn read_case_phases(
    case: &CMCase,
    case_dir: &std::path::Path,
) -> Result<(RawPhase, Option<RawPhase>, [u32; 3]), CMError> {
    let read_phase = |flow_type: CMExportType,
                      volume_type: CMExportType,
                      identifier: PhaseCM|
     -> Result<Option<RawPhase>, CMError> {
        let (Some(flow_path), Some(volume_path)) = (
            case.resolve(path_str(case_dir)?, flow_type),
            case.resolve(path_str(case_dir)?, volume_type),
        ) else {
            return Ok(None);
        };

        let (Some(flow), Some(volume)) = (
            RawDataFlux::read_raw(flow_path),
            RawDataScalar::read_raw(volume_path),
        ) else {
            return Err(CMError::Custom(format!(
                "Error reading {:?} of case {}",
                identifier,
                case_dir.display()
            )));
        };

        Ok(Some(RawPhase {
            flow,
            volume,
            identifier,
        }))
    };

    let (liquid_flow, liquid_volume) = PAIRS.0;
    let (gas_flow, gas_volume) = PAIRS.1;

    let liquid = read_phase(liquid_flow, liquid_volume, PhaseCM::Liquid)?.ok_or_else(|| {
        CMError::Custom(format!(
            "Case {} does not provide a liquid flow map",
            case_dir.display()
        ))
    })?;
    let gas = read_phase(gas_flow, gas_volume, PhaseCM::Gas)?;

    Ok((liquid, gas, case.n_div))
}

fn path_str(path: &std::path::Path) -> Result<&str, CMError> {
    path.to_str()
        .ok_or_else(|| CMError::Custom(format!("Non UTF-8 path {}", path.display())))
}

const MERGE_FOLDER_NAME: &str = "merged";

//public
impl Generator {
    pub fn new() -> Self {
        Self {
            raw_phase: Default::default(),
            existing_case: Default::default(),
        }
    }

    pub fn generate_0d(
        &mut self,
        descriptor: Reactor0DDescriptor,
        dest: Option<String>,
    ) -> Result<CMCase, CMError> {
        self.impl_generate_0d(descriptor, None, dest)
    }

    pub fn generate_1d(
        &mut self,
        descriptor: PFRDescription,
        out_dir: Option<String>,
    ) -> Result<CMCase, CMError> {
        //Method expects descriptor has been validated with is_valid method

        let mut case = CMCase::default();
        case.n_div = [0, 0, descriptor.n_compartment as u32];

        self.impl_generate_1d(&mut case, &descriptor, PhaseCM::Liquid, out_dir.clone())?;
        if descriptor.gas_fraction != 0. {
            self.impl_generate_1d(&mut case, &descriptor, PhaseCM::Gas, out_dir)?;
        }

        Ok(case)
    }

    pub fn merge_from_memory(
        &self,
        connections: Option<[RawDataFlux; 2]>,
    ) -> Result<GenerateContract, CMError> {
        let reactors = self.phases_by_reactor();
        let has_gas = reactors.iter().any(|(_, gas)| gas.is_some());

        //A liquid-only reactor of a two-phase domain still occupies its gas compartments,
        //skipping it would shift every gas id coming after it
        let filler: Vec<Option<RawPhase>> = reactors
            .iter()
            .map(|(liquid, gas)| {
                (has_gas && gas.is_none())
                    .then(|| default_gas_phase(liquid.flow.header.n_zone as usize))
            })
            .collect();

        let liquid_phase = reactors.iter().map(|(liquid, _)| *liquid);
        let gas_phase = reactors
            .iter()
            .zip(&filler)
            .filter_map(|((_, gas), filler)| gas.or(filler.as_ref()));

        let case = CMCase::default();
        let relative = Some(String::from(MERGE_FOLDER_NAME));

        let (liquid_phase, gas_phase) = Self::impl_merge(liquid_phase, gas_phase, connections)?;

        Ok(GenerateContract::new(
            case,
            liquid_phase,
            gas_phase,
            relative,
        ))
    }

    ///Phases of each reactor in declaration order. Every reactor pushes its liquid phase first
    ///and its gas one right after when it has one, which is what pairs them back together.
    fn phases_by_reactor(&self) -> Vec<(&RawPhase, Option<&RawPhase>)> {
        let mut reactors: Vec<(&RawPhase, Option<&RawPhase>)> = Vec::new();
        for phase in &self.raw_phase {
            match phase.identifier {
                PhaseCM::Liquid => reactors.push((phase, None)),
                PhaseCM::Gas => {
                    if let Some(reactor) = reactors.last_mut() {
                        reactor.1 = Some(phase);
                    }
                }
            }
        }
        reactors
    }

    ///Declare a reactor whose flow map already exists instead of being generated. Its case is
    ///read where it lies, merge resolves the reactor id through existing_case.
    pub fn add_existing_case(
        &mut self,
        id: &str,
        case_dir: &str,
        keep_in_memory: bool,
    ) -> Result<(), CMError> {
        let case_dir = PathBuf::from(case_dir);
        let case = CMCaseJson::read_case(&case_dir.join(DEFAULT_CASE_FILE_NAME))?;

        //A recursive case holds one flow map per i_* folder, it is used where it lies
        if keep_in_memory && !case.is_recursive {
            let (liquid, gas, _) = read_case_phases(&case, &case_dir)?;
            self.raw_phase.push(liquid);
            if let Some(gas) = gas {
                self.raw_phase.push(gas);
            }
        }

        self.existing_case.insert(id.to_owned(), case_dir);
        Ok(())
    }

    ///Whether a case read from an existing flow map is recursive
    pub fn has_recursive_case(&self) -> Result<bool, CMError> {
        for case_dir in self.existing_case.values() {
            if CMCaseJson::read_case(&case_dir.join(DEFAULT_CASE_FILE_NAME))?.is_recursive {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn merge(
        &self,
        root_dir: impl AsRef<std::path::Path>,
        ids: &[String],
        connections: Option<[RawDataFlux; 2]>,
    ) -> Result<GenerateContract, CMError> {
        let mut n_div = [0, 0, 0];
        //helper
        let mut add_ndiv = |n: &[u32; 3]| {
            n_div[0] += n[0];
            n_div[1] += n[1];
            n_div[2] += n[2];
        };

        //prealloc
        let mut liquid_flows = Vec::with_capacity(ids.len());
        let mut liquid_volumes = Vec::with_capacity(ids.len());
        let mut gas_flows = Vec::with_capacity(ids.len());
        let mut gas_volumes = Vec::with_capacity(ids.len());

        let mut impl_merge_reactor = |id: &String| -> Result<(), CMError> {
            //An existing flow map stays where it is, a generated one is written next to its peers
            let case_dir = self
                .existing_case
                .get(id)
                .cloned()
                .unwrap_or_else(|| root_dir.as_ref().join(id));
            //TODO: recursive merge
            let case = CMCaseJson::read_case(&case_dir.join(DEFAULT_CASE_FILE_NAME))?;
            let (liquid, gas, partial_n_div) = read_case_phases(&case, &case_dir)?;

            let n_zone = liquid.flow.header.n_zone as usize;
            add_ndiv(&partial_n_div);
            liquid_flows.push(liquid.flow);
            liquid_volumes.push(liquid.volume);

            // Default implementation of RawFlux implies correct workaround
            let gas = gas.unwrap_or_else(|| default_gas_phase(n_zone));
            gas_flows.push(gas.flow);
            gas_volumes.push(gas.volume);

            Ok(())
        };

        ids.iter().try_for_each(&mut impl_merge_reactor)?;

        let merge_path = root_dir.as_ref().join(MERGE_FOLDER_NAME);

        std::fs::create_dir_all(&merge_path)?;
        let mut case = CMCase::default();
        case.n_div = n_div;

        let liquid_phases = raw_phase_from_flow_vol(liquid_flows, liquid_volumes, PhaseCM::Liquid);
        let gas_phases = raw_phase_from_flow_vol(gas_flows, gas_volumes, PhaseCM::Gas);

        let (liquid_phase, gas_phase) =
            Self::impl_merge(liquid_phases.iter(), gas_phases.iter(), connections)?;

        Ok(GenerateContract::new(
            // &path,
            case,
            liquid_phase,
            gas_phase,
            None,
        ))
    }
}

//private impl
impl Generator {
    fn generate_0d_phase(
        &mut self,
        case: &mut CMCase,
        volume: f64,
        phase: PhaseCM,
        dest: Option<String>,
    ) -> Result<(), CMError> {
        let mut phase = cmtool_data::RawPhase::new(1, 1, phase);
        phase.flow.fluxes[0] = Default::default(); //Not usefull because new already makes default
        phase.volume.values.push(volume.into());

        match dest {
            Some(s) => {
                *case = GenerateContract::new_single_phase(case.clone(), phase, None).write(&s)?;
                Ok(())
            }
            None => {
                self.raw_phase.push(phase);
                Ok(())
            }
        }
    }

    fn impl_generate_0d(
        &mut self,
        descriptor: Reactor0DDescriptor,
        fields: Option<&[Field0D]>,
        dest: Option<String>,
    ) -> Result<CMCase, CMError> {
        let mut case = CMCase::default();
        case.n_div = [1, 0, 0];

        self.generate_0d_phase(
            &mut case,
            descriptor.liquid_volume(),
            PhaseCM::Liquid,
            dest.clone(),
        )?;
        let gas_volume = descriptor.gas_volume();
        if gas_volume != 0. {
            self.generate_0d_phase(&mut case, gas_volume, PhaseCM::Gas, dest)?;
        }

        if let Some(_scalars) = fields {
            todo!("Scalar field")
        }

        Ok(case)
    }

    fn impl_generate_1d(
        &mut self,
        case: &mut CMCase,
        descriptor: &PFRDescription,
        phase_d: PhaseCM,
        out_dir: Option<String>,
    ) -> Result<(), CMError> {
        //Get needed info
        let &PFRDescription {
            n_compartment,
            length,
            diameter,
            axial_dispersion,
            ..
        } = descriptor;

        let (volume_fraction, flow) = descriptor.extract_volume_flow(phase_d);

        debug_assert!(length > 0.);
        debug_assert!(diameter > 0.);
        debug_assert!(flow >= 0.);
        debug_assert!(axial_dispersion >= 0.);
        debug_assert!(volume_fraction <= 1. && volume_fraction > 0.);

        //Geometrical data

        let dx = length / (n_compartment as f64);
        let reactor_section_area = std::f64::consts::PI * diameter.powf(2.) / 4.;
        let compartment_volume = volume_fraction * dx * reactor_section_area;
        let n_flow = n_compartment - 1;

        let effective_area = volume_fraction * reactor_section_area;

        //PreCalculate velocity
        let velocity = flow / effective_area;
        let convective_flow = flow;
        let numerical_dispersion = 0.5 * velocity * dx; //Upwind schema is meant for Peclet >2
        let corrected_dispersion = (axial_dispersion - numerical_dispersion).max(0.0);
        let diffusive_flow = effective_area * corrected_dispersion / dx;
        let flow_source_target = convective_flow + diffusive_flow;
        let flow_target_source = diffusive_flow;

        // let flow_source_target = reactor_section_area / dx * (flow_velocity + axial_dispersion);
        // let flow_target_source = reactor_section_area / dx * axial_dispersion;

        //Discretization should preserve geometrical volume
        assert!(
            ((compartment_volume * n_compartment as f64)
                - (volume_fraction * reactor_section_area * length))
                .abs()
                < 1e-5
        );

        let mut phase = RawPhase::new(n_compartment, n_flow, phase_d);

        //n_flow != n_compartment, need to set volume separately
        phase.volume = RawDataScalar::from(vec![compartment_volume; n_compartment]); //Scalar values are not preallo

        //Set flow for each compartment
        for (current_index, flow) in phase.flow.fluxes.iter_mut().enumerate() {
            flow.id_source = current_index as u32;
            flow.id_target = (current_index + 1) as u32;
            flow.flux_source_target = flow_source_target;
            flow.flux_target_source = flow_target_source;
        }

        //Select whether generate in place or defered
        if let Some(s) = out_dir {
            *case = GenerateContract::new_single_phase(case.clone(), phase, None).write(&s)?;
            // GenerateContract::write_phase(&s, case, phase, None)?;
        } else {
            self.raw_phase.push(phase);
        }

        Ok(())
    }

    fn merge_phase<'a, I>(
        // flows: Vec<RawDataFlux>,
        // volumes: Vec<RawDataScalar>
        phases: I,
        connections: Option<RawDataFlux>,
    ) -> Result<RawPhase, CMError>
    where
        I: Iterator<Item = &'a RawPhase>,
    {
        let phases = &mut phases.into_iter().peekable();

        if phases.peek().is_none() {
            return Err(CMError::Custom("Empty phases".to_owned()));
        }

        let next = phases.peek().unwrap();

        let mut phase = RawPhase::new(0, 0, next.identifier);

        let offset_compartment = std::cell::Cell::new(0u32);
        let incr_id = |mut flow: RawFlux| -> RawFlux {
            flow.id_source += offset_compartment.get();
            flow.id_target += offset_compartment.get();
            flow
        };
        phases.for_each(|p| {
            let rd = &p.flow;
            let v = &p.volume;
            phase.flow.header.n_zone += rd.header.n_zone;
            phase.volume.header.n_zone += rd.header.n_zone;
            phase.flow.header.n_fluxes += rd.header.n_fluxes;
            phase
                .flow
                .fluxes
                .extend(rd.fluxes.iter().map(|&flux| incr_id(flux)));
            phase.volume.values.extend(v.values.clone());
            offset_compartment.set(offset_compartment.get() + rd.header.n_zone);
        });

        if let Some(connections) = connections {
            phase.flow.header.n_fluxes += connections.header.n_fluxes;
            phase.flow.fluxes.extend(connections.fluxes);
        }

        //The header is accumulated apart from the fluxes, they cannot disagree
        if phase.flow.fluxes.len() != phase.flow.header.n_fluxes as usize {
            return Err(CMError::Custom(format!(
                "Merged {:?} phase holds {} fluxes but its header declares {}",
                phase.identifier,
                phase.flow.fluxes.len(),
                phase.flow.header.n_fluxes
            )));
        }

        Ok(phase)
    }

    fn impl_merge<'a>(
        liquid_phase: impl Iterator<Item = &'a RawPhase>,
        gas_phase: impl Iterator<Item = &'a RawPhase>,
        connections: Option<[RawDataFlux; 2]>,
    ) -> Result<(RawPhase, Option<RawPhase>), CMError> {
        let liquid_connection = connections.as_ref().map(|c| c[0].clone());
        let gas_connection = connections.as_ref().map(|c| c[1].clone());

        let merged_liquid_phase = Self::merge_phase(liquid_phase, liquid_connection)?;
        let gas_phase = &mut gas_phase.peekable();
        let merged_gas_phase = if gas_phase.peek().is_some() {
            Some(Self::merge_phase(gas_phase, gas_connection)?)
        } else {
            None
        };
        Ok((merged_liquid_phase, merged_gas_phase))
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    fn g_descriptor_pfr() -> PFRDescription {
        let l = 1.;
        let d = 0.2;
        let alpha_g = 0.1;

        PFRDescription::new(10, l, d, 0.01, 0.01, alpha_g, 1e-9).unwrap()
    }

    #[test]
    fn test_0d() {
        let path = "/tmp/test_0d";
        std::fs::create_dir_all(path).unwrap();

        let case = Generator::new()
            .generate_0d(
                Reactor0DDescriptor::from_fraction(10., 0.2).expect("descriptor"),
                Some(path.to_owned()),
            )
            .expect("case");

        let liquid_volume_path = case
            .resolve(path, cmtool_data::CMExportType::Volume(PhaseCM::Liquid))
            .expect("path");

        let liquid_volume =
            cmtool_data::RawDataScalar::read_raw(liquid_volume_path.clone()).expect("Liquid error");
        let gas_volume_path = case
            .resolve(path, cmtool_data::CMExportType::Volume(PhaseCM::Gas))
            .expect("path");

        let gas_volume =
            cmtool_data::RawDataScalar::read_raw(gas_volume_path.clone()).expect("gas_volume");
        std::fs::remove_dir_all(path).unwrap();

        assert_eq!(gas_volume.values.len(), 1);
        assert_eq!(gas_volume.values[0].value, 2.0);
        assert_eq!(liquid_volume.values[0].value, 8.0);
    }

    #[test]
    fn test_merge_lazy() {
        let path = "/tmp/test_merge_lazy";
        std::fs::create_dir_all(path).unwrap();
        //same value in g_descriptor_pfr
        let l = 1.;
        let d = 0.2;

        let desc = g_descriptor_pfr();
        let alpha_g = desc.get_gas_fraction();
        //volume is h*pi*d^2/4
        let geo_volume = l * (d * d) * std::f64::consts::PI / 4.;
        assert!(geo_volume == desc.geometrical_volume());

        let mut generator = Generator::new();
        let _case = generator.generate_1d(desc, None).expect("case");

        let c = generator.merge_from_memory(None).expect("merge");

        let case = c.write(path).expect("write");
        let liquid_volume_path = case
            .resolve(path, cmtool_data::CMExportType::Volume(PhaseCM::Liquid))
            .unwrap();

        let liquid_volume: f64 = cmtool_data::RawDataScalar::read_raw(liquid_volume_path.clone())
            .expect("Liquid error")
            .values
            .iter()
            .map(|v| v.value)
            .sum();
        std::fs::remove_dir_all(path).unwrap();

        assert!(liquid_volume - (1. - alpha_g) * geo_volume < 1e-9);
    }

    #[test]
    fn test_merge_phase_2() {
        let path = "/tmp/test_merge_phase_2";
        std::fs::create_dir_all(path).unwrap();

        let v_0d = 10.;
        let n_c = 10;

        let desc_pfr = g_descriptor_pfr();
        let alpha_g = desc_pfr.get_gas_fraction();
        let geo_volume = desc_pfr.geometrical_volume();
        let desc_0d = Reactor0DDescriptor::from_fraction(v_0d, alpha_g).expect("descriptor");

        let mut gene = Generator::new();

        gene.generate_1d(desc_pfr, None).unwrap();
        gene.generate_0d(desc_0d, None).unwrap();

        let gc = gene.merge_from_memory(None).unwrap();

        let case = gc.write(path).unwrap();

        let liquid_volume_path = case
            .resolve(path, cmtool_data::CMExportType::Volume(PhaseCM::Liquid))
            .expect("path");

        let liquid_volume =
            cmtool_data::RawDataScalar::read_raw(liquid_volume_path.clone()).expect("Liquid error");
        assert!(liquid_volume.header.n_zone as usize == n_c + 1);

        let total_volume: f64 = liquid_volume.values.iter().map(|v| v.value).sum();
        let expected_volume = (1. - alpha_g) * (geo_volume + v_0d);
        assert!((total_volume - expected_volume).abs() < 1e-9);

        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn test_merge_phase_1() {
        let path = "/tmp/test_merge";
        std::fs::create_dir_all(path).unwrap();
        let desc_pfr = g_descriptor_pfr();
        let alpha_g = desc_pfr.get_gas_fraction();
        let geo_volume = desc_pfr.geometrical_volume();

        let case = Generator::new()
            .generate_1d(desc_pfr, Some(path.to_owned()))
            .expect("case");
        let liquid_volume_path = case
            .resolve(path, cmtool_data::CMExportType::Volume(PhaseCM::Liquid))
            .expect("path");

        let liquid_volume: f64 = cmtool_data::RawDataScalar::read_raw(liquid_volume_path.clone())
            .expect("Liquid error")
            .values
            .iter()
            .map(|v| v.value)
            .sum();

        //volume is h*pi*d^2/4
        std::fs::remove_dir_all(path).unwrap();
        assert!(
            liquid_volume - (1. - alpha_g) * geo_volume < 1e-9,
            "liquid_volume {}, alpha {}, geo_volume {}",
            liquid_volume,
            alpha_g,
            geo_volume
        );
    }

    #[test]
    fn test_1d() {
        let path = "/tmp/test_1d";
        std::fs::create_dir_all(path).unwrap();
        let l = 1.;
        let d = 0.2;
        let alpha_g = 0.1;

        let desc = PFRDescription {
            n_compartment: 10,
            length: l,
            diameter: d,
            liquid_flow: 0.01,
            gas_flow: 0.001,
            gas_fraction: alpha_g,
            axial_dispersion: 1e-9,
        };

        let case = Generator::new()
            .generate_1d(desc, Some(path.to_owned()))
            .expect("case");
        let liquid_volume_path = case
            .resolve(path, cmtool_data::CMExportType::Volume(PhaseCM::Liquid))
            .expect("path");

        let liquid_volume: f64 = cmtool_data::RawDataScalar::read_raw(liquid_volume_path.clone())
            .expect("Liquid error")
            .values
            .iter()
            .map(|v| v.value)
            .sum();

        let gas_volume_path = case
            .resolve(path, cmtool_data::CMExportType::Volume(PhaseCM::Gas))
            .expect("path");
        let gas_volume: f64 = cmtool_data::RawDataScalar::read_raw(gas_volume_path.clone())
            .expect("gas error")
            .values
            .iter()
            .map(|v| v.value)
            .sum();

        //volume is h*pi*d^2/4
        let geo_volume = l * (d * d) * std::f64::consts::PI / 4.;
        std::fs::remove_dir_all(path).unwrap();
        assert!(
            (liquid_volume - (1. - alpha_g) * geo_volume).abs() < 1e-9,
            "liquid_volume {}, alpha {}, geo_volume {}",
            liquid_volume,
            alpha_g,
            geo_volume
        );

        assert!(
            ((liquid_volume + gas_volume) - geo_volume).abs() < 1e-9,
            "liquid_volume {}, gas_volume {}, geo_volume {}",
            liquid_volume,
            gas_volume,
            geo_volume
        );
    }
}
