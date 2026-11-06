// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{CMExportType, DataError, PhaseCM, RawData, RawDataScalar};
use serde::{Deserialize, Serialize};
use std::io::{BufReader, Read, Write};
use std::{collections::HashMap, fs, path::Path};

/// Represents a case configuration for a computational model analysis.
///
/// Each `CMCase` contains information about the number of divisions, a description of the case,
/// the time spent per flow map, and paths to exported data based on different types.
///
/// # Fields
///
/// * `n_div` - An array of three unsigned integers representing the number of divisions in each dimension.
/// * `description` - A string describing the case configuration.
/// * `time_per_flow_map` - A floating-point value representing the time per flow map in seconds.
/// * `paths` - A map from export types to file paths where the data can be accessed.
#[derive(Serialize, Deserialize, Debug, Default, Clone)]
pub struct CMCase {
    pub n_div: [u32; 3],
    pub description: String,
    pub time_per_flow_map: f64,
    paths: HashMap<CMExportType, String>,
    /// Whether the case is spread over sibling `i_0/`, `i_1/`, … folders.
    ///
    /// The serialized name is misspelled (`is_reursive`) and is kept as-is for
    /// backwards compatibility with every case file already written; the
    /// correctly spelled `is_recursive` is accepted on read as well.
    #[serde(rename = "is_reursive", alias = "is_recursive")]
    pub is_recursive: bool,
}

impl std::fmt::Display for CMCase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "CMCase Configuration:")?;
        writeln!(
            f,
            "  - Number of Divisions: [{}x{}x{}]",
            self.n_div[0], self.n_div[1], self.n_div[2]
        )?;
        writeln!(f, "  - Description: {}", self.description)?;
        writeln!(
            f,
            "  - Time per Flow Map: {:.2} seconds",
            self.time_per_flow_map
        )?;

        // Show paths, iterating over the HashMap
        writeln!(f, "  - Export Paths:\n")?;
        for export_type in self.paths.keys() {
            writeln!(f, "    - {}\n", String::from(export_type.clone()))?;
        }

        writeln!(
            f,
            "  - Recursive: {}",
            if self.is_recursive { "Yes" } else { "No" }
        )?;
        Ok(())
    }
}

pub const DEFAULT_CASE_FILE_NAME: &str = "cma_case";

impl CMCase {
    pub fn n_compartment(&self) -> u32 {
        if self.n_div.contains(&0) {
            return 1; //FIXME
        }
        self.n_div.iter().product()
    }

    pub fn toggle_recursive(&mut self) {
        self.is_recursive = !self.is_recursive;
    }

    pub fn is_two_phase_flow(&self) -> bool {
        self.paths.contains_key(&CMExportType::Volume(PhaseCM::Gas))
    }

    pub fn add(&mut self, stype: impl Into<CMExportType>, relative_path: &str) {
        self.paths.insert(stype.into(), relative_path.to_string());
    }

    pub fn resolve(&self, root: &str, stype: impl Into<CMExportType>) -> Option<String> {
        let rel = self.paths.get(&stype.into())?;
        Some(Path::new(root).join(rel).to_str()?.to_string())
    }

    pub fn resolve_all(&self, root: &str, stype: impl Into<CMExportType>) -> Option<Vec<String>> {
        let stype = stype.into();
        let rel = self.paths.get(&stype)?;
        if self.is_recursive {
            Some(
                self.get_folders(root)
                    .ok()?
                    .iter()
                    .map(|folder_name| {
                        Path::new(root)
                            .join(folder_name)
                            .join(rel)
                            .to_str()
                            .map(|s| s.to_string())
                    })
                    .collect::<Option<Vec<_>>>()?,
            )
        } else {
            let pa = self.resolve(root, stype)?;
            Some(vec![pa])
        }
    }

    pub fn prepend_path(mut self, prep: &str) -> Self {
        for (_key, path) in self.paths.iter_mut() {
            *path = format!("{}/{}", prep, path);
        }
        self
    }

    /// Lists the `i_<n>` sub-folders of `root`, ordered by `<n>`.
    ///
    /// # Errors
    /// Returns `DataError::IO` if `root` cannot be read (missing, not a
    /// directory, no permission).
    pub fn get_folders(&self, root: &str) -> Result<Vec<String>, DataError> {
        let mut folders: Vec<(usize, String)> = std::fs::read_dir(root)?
            .filter_map(|entry| {
                let dir = entry.ok()?;
                let file_name = dir.file_name();
                let file_name_str = file_name.to_string_lossy();
                let index: usize = file_name_str.strip_prefix("i_")?.parse().ok()?;
                Some((index, file_name_str.to_string()))
            })
            .collect();

        folders.sort_by_key(|(index, _)| *index);
        Ok(folders.into_iter().map(|(_, name)| name).collect())
    }

    fn check(&self) -> bool {
        let has_gas_volume = self.paths.contains_key(&CMExportType::Volume(PhaseCM::Gas));
        let has_gas_flow = self.paths.contains_key(&CMExportType::Flow(PhaseCM::Gas));

        let has_liq_volume = self
            .paths
            .contains_key(&CMExportType::Volume(PhaseCM::Liquid));
        let has_liq_flow = self
            .paths
            .contains_key(&CMExportType::Flow(PhaseCM::Liquid));

        let ok_gas = if has_gas_volume && !has_gas_flow {
            false
        } else {
            // !(has_gas_flow && !has_gas_volume)
            !has_gas_flow || has_gas_volume
        };

        let ok_liq = if has_liq_volume && !has_liq_flow {
            false
        } else {
            // !(has_liq_flow && !has_liq_volume)
            !has_liq_flow || has_liq_volume
        };

        //An open phase has both an inlet and an outlet, on a flow map
        let ok_open = [PhaseCM::Liquid, PhaseCM::Gas].iter().all(|&phase| {
            let has_inlet = self.paths.contains_key(&CMExportType::Inlet(phase));
            let has_outlet = self.paths.contains_key(&CMExportType::Outlet(phase));
            let has_flow = self.paths.contains_key(&CMExportType::Flow(phase));
            has_inlet == has_outlet && (!has_inlet || has_flow)
        });

        ok_liq && ok_gas && ok_open
    }

    ///Compartments the phase enters through with their flow, None for a closed phase.
    ///`root` is the folder of the flow map (`i_<n>` for a recursive case)
    pub fn get_inlet(&self, root: &str, phase: PhaseCM) -> Option<Vec<(usize, f64)>> {
        self.read_boundary(root, CMExportType::Inlet(phase))
    }

    ///Compartments the phase leaves through with their flow, None for a closed phase.
    ///`root` is the folder of the flow map (`i_<n>` for a recursive case)
    pub fn get_outlet(&self, root: &str, phase: PhaseCM) -> Option<Vec<(usize, f64)>> {
        self.read_boundary(root, CMExportType::Outlet(phase))
    }

    //The file is dense, a compartment outside the boundary holds 0
    fn read_boundary(&self, root: &str, stype: CMExportType) -> Option<Vec<(usize, f64)>> {
        let scalar = RawDataScalar::read_raw(self.resolve(root, stype)?)?;
        Some(
            scalar
                .values
                .iter()
                .enumerate()
                .filter(|(_, v)| v.value != 0.)
                .map(|(zone, v)| (zone, v.value))
                .collect(),
        )
    }

    pub fn new(
        n_div: [u32; 3],
        time_per_flow_map: f64,
        description: Option<String>,
        recursive: bool,
    ) -> Self {
        let description = description.unwrap_or(String::from("Case"));
        Self {
            n_div,
            time_per_flow_map,
            is_recursive: recursive,
            description,
            paths: HashMap::new(),
        }
    }
}

/// A trait for reading a `CMCase` from a specified path.
///
/// Implement this trait for types that are capable of reading a case configuration
/// from disk or another storage medium.
pub trait CMCaseReader {
    /// Reads a `CMCase` from the given path.
    ///
    /// # Arguments
    ///
    /// * `path` - A reference to the `Path` from which to read the case configuration.
    ///
    /// # Returns
    ///
    /// Returns a `Result` with a `CMCase` on success or a `DataError` on failure.
    fn read_case(path: &Path) -> Result<CMCase, DataError>;
}

pub fn read_case(path: &Path) -> Result<CMCase, DataError> {
    let mut file = std::fs::File::open(path)?;
    let mut buffer = [0; 4]; // read the first few bytes
    let n = file.read(&mut buffer)?;

    // Simple heuristic: if starts with '{' or '[' treat as JSON
    if n > 0 && (buffer[0] == b'{' || buffer[0] == b'[') {
        CMCaseJson::read_case(path)
    } else {
        CCMCaseInfo::read_case(path)
    }
}

/// A trait for writing a `CMCase` to a specified path.
///
/// Implement this trait for types that are capable of writing a case configuration
/// to disk or another storage medium.
pub trait CMCaseWriter {
    /// Writes a `CMCase` to the given path.
    ///
    /// # Arguments
    ///
    /// * `case` - The `CMCase` instance to write.
    /// * `path` - A reference to the `Path` where the case configuration should be written.
    ///
    /// # Returns
    ///
    /// Returns a `Result` indicating success or a `DataError` on failure.
    fn write_case(case: CMCase, path: &Path) -> Result<(), DataError>;
}
/// A type responsible for reading and writing `CMCase` instances to/from JSON files.
pub struct CMCaseJson;

/// A type responsible for reading and writing `CMCase` instances C comparible (binary) files.
pub struct CCMCaseInfo;

impl CMCaseReader for CMCaseJson {
    fn read_case(path: &Path) -> Result<CMCase, DataError> {
        let mut file = std::fs::File::open(path)?;
        let mut contents = String::new();
        file.read_to_string(&mut contents)?;

        let case = serde_json::from_str(&contents).map_err(|_| DataError::Serde)?;
        Ok(case)
    }
}

impl CMCaseWriter for CMCaseJson {
    fn write_case(case: CMCase, path: &Path) -> Result<(), DataError> {
        if !case.check() {
            return Err(DataError::IncorectCase);
        }

        let json_string = serde_json::to_string(&case).map_err(|_| DataError::Serde)?;
        let mut file = std::fs::File::create(path)?;
        file.write_all(json_string.as_bytes())?;

        Ok(())
    }
}

impl CMCaseReader for CCMCaseInfo {
    fn read_case(path: &Path) -> Result<CMCase, DataError> {
        //C Caseformat do not have recursive flag, manual detection here:

        // `parent()` is `None` only for a root path, and `Some("")` for a bare
        // file name — both mean "the current directory" here.
        let root = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let is_recursive = std::fs::read_dir(root)
            .map(|entries| {
                entries.flatten().any(|dir| {
                    dir.file_name()
                        .to_string_lossy()
                        .strip_prefix("i_")
                        .is_some_and(|index| index.parse::<usize>().is_ok())
                })
            })
            .unwrap_or(false);

        let file = fs::File::open(path)?;
        let mut buffer = BufReader::new(file);

        let mut char_buf = [0u8; 1];
        let mut buf = [0u8; 4];
        let mut buffer_8bytes = [0u8; 8];

        let mut case = CMCase::default();
        if is_recursive {
            case.toggle_recursive();
        }
        for i in &mut case.n_div {
            buffer.read_exact(&mut buf)?;
            *i = u32::from_le_bytes(buf);
        }

        buffer.read_exact(&mut buf)?;
        let string_size = u32::from_le_bytes(buf);

        let mut string_buf = vec![0; string_size as usize];
        buffer.read_exact(&mut string_buf)?;
        case.description = String::from_utf8(string_buf).map_err(|_| DataError::BadData)?;

        buffer.read_exact(&mut buffer_8bytes)?;

        case.time_per_flow_map = f64::from_le_bytes(buffer_8bytes);

        buffer.read_exact(&mut buffer_8bytes)?;
        let map_size = usize::from_le_bytes(buffer_8bytes);

        for _ in 0..map_size {
            buffer.read_exact(&mut char_buf)?;

            let key = CMExportType::from(i8::from_le_bytes(char_buf));

            buffer.read_exact(&mut buf)?;
            let string_size = u32::from_le_bytes(buf);

            let mut string_buf = vec![0; string_size as usize];
            buffer.read_exact(&mut string_buf)?;
            let value = String::from_utf8(string_buf).map_err(|_| DataError::BadData)?;

            case.paths.insert(key, value);
        }

        Ok(case)
    }
}

#[allow(deprecated)]
impl CMCaseWriter for CCMCaseInfo {
    fn write_case(case: CMCase, path: &Path) -> Result<(), DataError> {
        if !case.check() {
            return Err(DataError::BadData);
        }

        let mut file = std::fs::File::create(path)?;

        for &div in &case.n_div {
            file.write_all(&div.to_le_bytes())?;
        }

        let description_bytes = case.description.as_bytes();
        file.write_all(&(description_bytes.len() as u32).to_le_bytes())?;
        file.write_all(description_bytes)?;

        file.write_all(&case.time_per_flow_map.to_le_bytes())?;

        //Open phase entries are not part of the legacy format
        let legacy_paths: Vec<_> = case
            .paths
            .iter()
            .filter_map(|(key, value)| {
                Some((crate::CMAExportType::try_from(key.clone()).ok()?, value))
            })
            .collect();
        file.write_all(&(legacy_paths.len() as u64).to_le_bytes())?;

        for (key, value) in legacy_paths {
            file.write_all(&(key as i8).to_le_bytes())?;
            let value_bytes = value.as_bytes();
            file.write_all(&(value_bytes.len() as u32).to_le_bytes())?;
            file.write_all(value_bytes)?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod test {

    use std::fs::remove_file;

    use super::*;

    fn commomn_read_test<T: CMCaseReader>() {
        let manifest_dir = env!("CARGO_MANIFEST_DIR"); // compile-time
        let binding = Path::new(manifest_dir)
            .join("test_data")
            .join(DEFAULT_CASE_FILE_NAME);
        let path = binding.as_path();

        println!("{:?}", path);

        let rcase = T::read_case(path);

        assert!(rcase.is_ok());

        let case = rcase.unwrap();

        assert!(case.n_div == [6, 6, 12]);
        assert!(case.description == *"Sanofi");
        assert!(case.time_per_flow_map == 0.);
        assert!(
            case.paths
                .get(&CMExportType::Volume(PhaseCM::Liquid))
                .unwrap()
                == "./raw/./vofL.raw"
        );

        eprintln!("{:?}", case)
    }

    fn commomn_write_read_test<T: CMCaseReader, F: CMCaseWriter>() {
        let manifest_dir = env!("CARGO_MANIFEST_DIR"); // compile-time
        let binding = Path::new(manifest_dir).join("test_data/cma_case");
        let path = binding.as_path();

        let rcase = T::read_case(path);

        assert!(rcase.is_ok());

        let case = rcase.unwrap();

        assert!(F::write_case(case, Path::new("./case_test")).is_ok());

        let wr_case = T::read_case(Path::new("./case_test"));
        assert!(wr_case.is_ok());
        let wr_case = wr_case.unwrap();
        assert!(wr_case.n_div == [6, 6, 12]);
        assert!(wr_case.description == *"Sanofi");
        assert!(wr_case.time_per_flow_map == 0.);
        assert!(
            wr_case
                .paths
                .get(&CMExportType::Volume(PhaseCM::Liquid))
                .unwrap()
                == "./raw/./vofL.raw"
        );

        std::fs::remove_file("./case_test").unwrap();
    }

    #[test]
    fn test_read_c_compatible() {
        commomn_read_test::<CCMCaseInfo>();
    }

    #[test]
    fn test_read_write_c_compatible() {
        commomn_write_read_test::<CCMCaseInfo, CCMCaseInfo>();
    }

    #[test]
    fn test_conversion() {
        let manifest_dir = env!("CARGO_MANIFEST_DIR"); // compile-time
        let binding = Path::new(manifest_dir)
            .join("test_data")
            .join(DEFAULT_CASE_FILE_NAME);
        let c_path = binding.as_path();

        let reference_case = CCMCaseInfo::read_case(c_path).unwrap();

        let rcase = CCMCaseInfo::read_case(c_path).unwrap();

        CMCaseJson::write_case(rcase, Path::new("test_2case.json")).unwrap();

        let converted = CMCaseJson::read_case(Path::new("test_2case.json")).unwrap();

        assert!(reference_case.n_div == converted.n_div);
        assert!(reference_case.description == converted.description);
        assert!(reference_case.time_per_flow_map == converted.time_per_flow_map);
        assert!(reference_case.paths == converted.paths);

        remove_file(Path::new("test_2case.json")).expect("Failed to remove test file")
    }

    fn common_write_read_test<T: CMCaseWriter + CMCaseReader>(path: &Path) -> Result<(), ()> {
        let case = CMCase {
            n_div: [4, 5, 1],
            description: "Test".to_string(),
            time_per_flow_map: 0.01,
            paths: HashMap::new(),
            is_recursive: false,
        };

        T::write_case(case, path).map_err(|_| ())?;
        let read_case = T::read_case(path).map_err(|_| ())?;
        assert!(read_case.n_div == [4, 5, 1]);
        assert!(read_case.description == *"Test");
        assert!(read_case.time_per_flow_map == 0.01);
        Ok(())
    }

    #[test]
    fn test_read_json() {
        let path = Path::new("test_case.json");
        let case = CMCase {
            n_div: [4, 5, 1],
            description: "Test".to_string(),
            time_per_flow_map: 0.01,
            paths: HashMap::new(),
            is_recursive: false,
        };

        CMCaseJson::write_case(case, path).expect("Failed to write case");
        let read_case = CMCaseJson::read_case(path).expect("Failed to read case");
        assert!(read_case.n_div == [4, 5, 1]);
        assert!(read_case.description == *"Test");
        assert!(read_case.time_per_flow_map == 0.01);

        remove_file(path).expect("Failed to remove test file");
    }

    #[test]
    fn test_read_write() {
        let path = Path::new("test_case_common.json");
        common_write_read_test::<CMCaseJson>(path).expect("Common write-read test failed");
        remove_file(path).expect("Failed to remove test file");
    }

    #[test]
    fn get_folders_on_missing_root_is_an_error() {
        let case = CMCase::new([1, 1, 1], 1., None, true);

        assert!(case.get_folders("./this_directory_does_not_exist").is_err());
        assert!(
            case.resolve_all(
                "./this_directory_does_not_exist",
                CMExportType::Flow(PhaseCM::Liquid)
            )
            .is_none()
        );
    }

    #[test]
    fn get_folders_is_ordered_numerically() {
        let root = std::env::temp_dir().join("cmtool_get_folders_test");
        let _ = std::fs::remove_dir_all(&root);
        // Created out of order, and with decoys that must be skipped.
        for name in ["i_10", "i_2", "i_0", "i_notanumber", "raw"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }

        let case = CMCase::new([1, 1, 1], 1., None, true);
        let folders = case.get_folders(root.to_str().unwrap()).unwrap();

        assert_eq!(folders, vec!["i_0", "i_2", "i_10"]);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn open_phase_needs_inlet_outlet_and_flow() {
        let mut case = CMCase::new([1, 1, 2], 1., None, false);
        case.add(CMExportType::Flow(PhaseCM::Gas), "flowG.raw");
        case.add(CMExportType::Volume(PhaseCM::Gas), "vofG.raw");
        case.add(CMExportType::Inlet(PhaseCM::Gas), "inletG.raw");
        assert!(!case.check());

        case.add(CMExportType::Outlet(PhaseCM::Gas), "outletG.raw");
        assert!(case.check());

        let mut no_flow = CMCase::new([1, 1, 2], 1., None, false);
        no_flow.add(CMExportType::Inlet(PhaseCM::Gas), "inletG.raw");
        no_flow.add(CMExportType::Outlet(PhaseCM::Gas), "outletG.raw");
        assert!(!no_flow.check());
    }

    #[test]
    fn legacy_ignores_open_phase() {
        let path = std::env::temp_dir().join("cmtool_legacy_open_cma_case");
        let mut case = CMCase::new([1, 1, 2], 1., None, false);
        case.add(CMExportType::Flow(PhaseCM::Gas), "flowG.raw");
        case.add(CMExportType::Volume(PhaseCM::Gas), "vofG.raw");
        case.add(CMExportType::Inlet(PhaseCM::Gas), "inletG.raw");
        case.add(CMExportType::Outlet(PhaseCM::Gas), "outletG.raw");

        CCMCaseInfo::write_case(case, &path).unwrap();
        let read = CCMCaseInfo::read_case(&path).unwrap();
        assert!(read.paths.contains_key(&CMExportType::Flow(PhaseCM::Gas)));
        assert!(!read.paths.contains_key(&CMExportType::Inlet(PhaseCM::Gas)));
        assert!(!read.paths.contains_key(&CMExportType::Outlet(PhaseCM::Gas)));

        remove_file(&path).unwrap();
    }

    #[test]
    fn get_inlet_drops_zeros() {
        let root = std::env::temp_dir().join("cmtool_get_inlet_test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        RawDataScalar::from([0., 0.5, 0., 0.25].as_slice())
            .write_raw(root.join("inletG.raw").to_str().unwrap())
            .unwrap();

        let mut case = CMCase::new([1, 1, 4], 1., None, false);
        case.add(CMExportType::Inlet(PhaseCM::Gas), "inletG.raw");
        let root_str = root.to_str().unwrap();

        assert_eq!(
            case.get_inlet(root_str, PhaseCM::Gas),
            Some(vec![(1, 0.5), (3, 0.25)])
        );
        assert_eq!(case.get_outlet(root_str, PhaseCM::Gas), None);
        assert_eq!(case.get_inlet(root_str, PhaseCM::Liquid), None);

        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The legacy binary reader used to build its strings with
    /// `from_utf8_unchecked`, which made a corrupt file undefined behaviour.
    #[test]
    fn c_compatible_rejects_invalid_utf8() {
        let path = std::env::temp_dir().join("cmtool_bad_utf8_cma_case");

        let mut bytes = Vec::new();
        for div in [6u32, 6, 12] {
            bytes.extend_from_slice(&div.to_le_bytes());
        }
        let description = [0xff_u8, 0xfe, 0xfd, 0xfc]; // not valid UTF-8
        bytes.extend_from_slice(&(description.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&description);
        bytes.extend_from_slice(&0f64.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes()); // empty path map
        std::fs::write(&path, &bytes).unwrap();

        assert!(matches!(
            CCMCaseInfo::read_case(&path),
            Err(DataError::BadData)
        ));

        remove_file(&path).unwrap();
    }

    /// The `is_recursive` field is serialized under its historical misspelling,
    /// so already-written case files keep loading.
    #[test]
    fn recursive_flag_keeps_its_legacy_wire_name() {
        let mut case = CMCase::new([1, 1, 1], 1., None, false);
        case.toggle_recursive();
        assert!(case.is_recursive);

        let json = serde_json::to_string(&case).unwrap();
        assert!(json.contains("\"is_reursive\":true"), "{}", json);

        let legacy: CMCase = serde_json::from_str(
            r#"{"n_div":[1,1,1],"description":"d","time_per_flow_map":1.0,"paths":{},"is_reursive":true}"#,
        )
        .unwrap();
        assert!(legacy.is_recursive);

        let renamed: CMCase = serde_json::from_str(
            r#"{"n_div":[1,1,1],"description":"d","time_per_flow_map":1.0,"paths":{},"is_recursive":true}"#,
        )
        .unwrap();
        assert!(renamed.is_recursive);
    }
}
