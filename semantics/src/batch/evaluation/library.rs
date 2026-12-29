//! The model libraries of KerML and SysML. Their functions and enumerations
//! have a meaning of their own, and they state nothing about a user's model.
use super::{Batch, Handle, Result};

impl Batch {
    /// Whether it specializes this element of the library. Nothing does if the
    /// library is not there.
    pub(super) fn specializes_standard(&self, h: Handle, path: &[&str]) -> Result<bool> {
        match self.standard_target(path)? {
            Some(general) => self.specializes(h, general),
            None => Ok(false),
        }
    }

    /// Whether the element belongs to a model library of the language: to the
    /// package of a library source that implied defaults of this name come
    /// from. A user can also mark a package as standard, and it says as much
    /// about a model as any other one.
    pub(super) fn in_language_library(&self, h: Handle) -> Result<bool> {
        // At the end the root namespace, a membership of it and its member.
        let (mut package, mut edge, mut top) = (h, h, h);
        while let Some(owner) = self.parent(top)? {
            (package, edge, top) = (edge, top, owner);
        }
        let name = self.name(package)?;
        Ok(
            PACKAGES.binary_search(&name).is_ok()
                && self.standard_target(&[name])? == Some(package),
        )
    }
}

/// The packages at the top of the libraries, sorted by name.
const PACKAGES: &[&str] = &[
    "Actions",
    "Allocations",
    "AnalysisCases",
    "AnalysisTooling",
    "Attributes",
    "Base",
    "BaseFunctions",
    "BooleanFunctions",
    "Calculations",
    "Cases",
    "CausationConnections",
    "CauseAndEffect",
    "Clocks",
    "CollectionFunctions",
    "Collections",
    "ComplexFunctions",
    "Connections",
    "Constraints",
    "ControlFunctions",
    "ControlPerformances",
    "DataFunctions",
    "DerivationConnections",
    "FeatureReferencingPerformances",
    "Flows",
    "ISQ",
    "ISQAcoustics",
    "ISQAtomicNuclear",
    "ISQBase",
    "ISQCharacteristicNumbers",
    "ISQChemistryMolecular",
    "ISQCondensedMatter",
    "ISQElectromagnetism",
    "ISQInformation",
    "ISQLight",
    "ISQMechanics",
    "ISQSpaceTime",
    "ISQThermodynamics",
    "ImageMetadata",
    "IntegerFunctions",
    "Interfaces",
    "Items",
    "KerML",
    "Links",
    "MeasurementRefCalculations",
    "MeasurementReferences",
    "Metadata",
    "Metaobjects",
    "ModelingMetadata",
    "NaturalFunctions",
    "NumericalFunctions",
    "Objects",
    "Observation",
    "OccurrenceFunctions",
    "Occurrences",
    "ParametersOfInterestMetadata",
    "Parts",
    "Performances",
    "Ports",
    "Quantities",
    "QuantityCalculations",
    "RationalFunctions",
    "RealFunctions",
    "RequirementDerivation",
    "Requirements",
    "RiskMetadata",
    "SI",
    "SIPrefixes",
    "SampledFunctions",
    "ScalarFunctions",
    "ScalarValues",
    "SequenceFunctions",
    "ShapeItems",
    "SpatialFrames",
    "SpatialItems",
    "StandardViewDefinitions",
    "StatePerformances",
    "StateSpaceRepresentation",
    "States",
    "StringFunctions",
    "SysML",
    "TensorCalculations",
    "Time",
    "TradeStudies",
    "Transfers",
    "TransitionPerformances",
    "TrigFunctions",
    "Triggers",
    "USCustomaryUnits",
    "UseCases",
    "VectorCalculations",
    "VectorFunctions",
    "VectorValues",
    "VerificationCases",
    "Views",
];
