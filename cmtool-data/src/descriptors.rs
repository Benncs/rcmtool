// SPDX-License-Identifier: GPL-3.0-or-later

use serde::{Deserialize, Serialize};

///Legacy type of exported type value in a CM model
#[deprecated(since = "0.1.4", note = "use CMExportType")]
//TODO remove where possible
#[derive(Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Debug, Hash, Clone, Copy)]
pub enum CMAExportType {
    LiquidFlow,
    GasFlow,
    GasVolume,
    LiquidVolume,
    EnergyDissipation,
    Kla,
    Other,
}

///Phase name in compartment model
#[derive(Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Debug, Hash, Clone, Copy)]
pub enum PhaseCM {
    Liquid,
    Gas,
}

impl PhaseCM {
    pub fn identifier(self) -> String {
        match self {
            Self::Liquid => String::from("L"),
            Self::Gas => String::from("G"),
        }
    }
}

impl From<PhaseCM> for String {
    fn from(val: PhaseCM) -> Self {
        match val {
            PhaseCM::Liquid => String::from("liquid"),
            PhaseCM::Gas => String::from("gas"),
        }
    }
}

/// Parses a phase from either its long name (`liquid`, `gas`) or its
/// [`PhaseCM::identifier`] (`L`, `G`), ignoring case.
impl std::str::FromStr for PhaseCM {
    type Err = crate::DataError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "liquid" | "l" => Ok(Self::Liquid),
            "gas" | "g" => Ok(Self::Gas),
            _ => Err(crate::DataError::BadData),
        }
    }
}

///Enum-Struct based improvement of 'CMAExportType'
#[derive(Serialize, Deserialize, PartialEq, Eq, Debug, Hash, Clone)]
#[serde(into = "String", try_from = "String")]
pub enum CMExportType {
    Flow(PhaseCM),
    Volume(PhaseCM),
    EnergyDissipation,
    Kla,
    Other(String),
    Inlet(PhaseCM),
    Outlet(PhaseCM),
}

#[allow(deprecated)]
impl From<CMAExportType> for CMExportType {
    fn from(value: CMAExportType) -> Self {
        match value {
            CMAExportType::LiquidFlow => Self::Flow(PhaseCM::Liquid),
            CMAExportType::GasFlow => Self::Flow(PhaseCM::Gas),
            CMAExportType::GasVolume => Self::Volume(PhaseCM::Gas),
            CMAExportType::LiquidVolume => Self::Volume(PhaseCM::Liquid),
            CMAExportType::EnergyDissipation => Self::EnergyDissipation,
            CMAExportType::Kla => Self::Kla,
            CMAExportType::Other => Self::Other("Unnamed".to_string()),
        }
    }
}

///Open phases are not part of the legacy format
#[allow(deprecated)]
impl TryFrom<CMExportType> for CMAExportType {
    type Error = crate::DataError;

    fn try_from(val: CMExportType) -> Result<Self, Self::Error> {
        match val {
            CMExportType::Flow(PhaseCM::Gas) => Ok(CMAExportType::GasFlow),
            CMExportType::Flow(PhaseCM::Liquid) => Ok(CMAExportType::LiquidFlow),
            CMExportType::Volume(PhaseCM::Gas) => Ok(CMAExportType::GasVolume),
            CMExportType::Volume(PhaseCM::Liquid) => Ok(CMAExportType::LiquidVolume),
            CMExportType::EnergyDissipation => Ok(CMAExportType::EnergyDissipation),
            CMExportType::Kla => Ok(CMAExportType::Kla),
            CMExportType::Other(_) => Ok(CMAExportType::Other),
            CMExportType::Inlet(_) | CMExportType::Outlet(_) => Err(crate::DataError::BadTypeCase),
        }
    }
}

///Name of the key in the case file
impl From<CMExportType> for String {
    fn from(val: CMExportType) -> Self {
        match val {
            CMExportType::Flow(PhaseCM::Liquid) => "LiquidFlow",
            CMExportType::Flow(PhaseCM::Gas) => "GasFlow",
            CMExportType::Volume(PhaseCM::Gas) => "GasVolume",
            CMExportType::Volume(PhaseCM::Liquid) => "LiquidVolume",
            CMExportType::EnergyDissipation => "EnergyDissipation",
            CMExportType::Kla => "Kla",
            CMExportType::Other(_) => "Other",
            CMExportType::Inlet(PhaseCM::Liquid) => "LiquidInlet",
            CMExportType::Outlet(PhaseCM::Liquid) => "LiquidOutlet",
            CMExportType::Inlet(PhaseCM::Gas) => "GasInlet",
            CMExportType::Outlet(PhaseCM::Gas) => "GasOutlet",
        }
        .to_string()
    }
}

impl TryFrom<String> for CMExportType {
    type Error = crate::DataError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "LiquidFlow" => Ok(Self::Flow(PhaseCM::Liquid)),
            "GasFlow" => Ok(Self::Flow(PhaseCM::Gas)),
            "GasVolume" => Ok(Self::Volume(PhaseCM::Gas)),
            "LiquidVolume" => Ok(Self::Volume(PhaseCM::Liquid)),
            "EnergyDissipation" => Ok(Self::EnergyDissipation),
            "Kla" => Ok(Self::Kla),
            "Other" => Ok(Self::Other("Unnamed".to_string())),
            "LiquidInlet" => Ok(Self::Inlet(PhaseCM::Liquid)),
            "LiquidOutlet" => Ok(Self::Outlet(PhaseCM::Liquid)),
            "GasInlet" => Ok(Self::Inlet(PhaseCM::Gas)),
            "GasOutlet" => Ok(Self::Outlet(PhaseCM::Gas)),
            _ => Err(crate::DataError::BadData),
        }
    }
}

impl CMExportType {
    pub fn default_filename(self) -> String {
        match self {
            Self::Flow(g) => {
                format!("flow{}.raw", g.identifier())
            }
            Self::Volume(g) => {
                format!("vof{}.raw", g.identifier())
            }
            Self::EnergyDissipation => "epsturb.raw".to_string(),
            Self::Kla => "kla.raw".to_string(),
            Self::Other(name) => {
                format!("m_{}.raw", name)
            }
            Self::Inlet(g) => {
                format!("inlet{}.raw", g.identifier())
            }
            Self::Outlet(g) => {
                format!("outlet{}.raw", g.identifier())
            }
        }
    }
}

impl From<i8> for CMExportType {
    fn from(value: i8) -> Self {
        match value {
            0 => CMExportType::Flow(PhaseCM::Liquid),
            1 => CMExportType::Flow(PhaseCM::Gas),
            2 => CMExportType::Volume(PhaseCM::Gas),
            3 => CMExportType::Volume(PhaseCM::Liquid),
            4 => CMExportType::EnergyDissipation,
            5 => CMExportType::Kla,
            6 => CMExportType::Other(String::from("Unnamed")),
            _ => panic!("Invalid value for CMAExportType: {}", value),
        }
    }
}

#[allow(deprecated)]
impl From<i8> for CMAExportType {
    fn from(value: i8) -> Self {
        match value {
            0 => CMAExportType::LiquidFlow,
            1 => CMAExportType::GasFlow,
            2 => CMAExportType::GasVolume,
            3 => CMAExportType::LiquidVolume,
            4 => CMAExportType::EnergyDissipation,
            5 => CMAExportType::Kla,
            6 => CMAExportType::Other,
            _ => panic!("Invalid value for CMAExportType: {}", value),
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn phase_string_format() {
        for phase in [PhaseCM::Liquid, PhaseCM::Gas] {
            let long: String = phase.into();
            assert_eq!(long.parse::<PhaseCM>().unwrap(), phase);
            assert_eq!(phase.identifier().parse::<PhaseCM>().unwrap(), phase);
        }

        assert_eq!("  GAS ".parse::<PhaseCM>().unwrap(), PhaseCM::Gas);
        assert_eq!("l".parse::<PhaseCM>().unwrap(), PhaseCM::Liquid);
        assert!("solid".parse::<PhaseCM>().is_err());
        assert!("".parse::<PhaseCM>().is_err());
    }
}
