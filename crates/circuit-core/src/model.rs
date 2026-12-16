use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Complete layout-free electrical design for a board (ADR-0001).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Circuit {
    pub id: Uuid,
    pub name: String,
    #[serde(default = "default_revision")]
    pub revision: u64,
    #[serde(default)]
    pub blocks: Vec<Block>,
    #[serde(default)]
    pub components: Vec<Component>,
    #[serde(default)]
    pub nets: Vec<Net>,
    #[serde(default)]
    pub erc_waivers: Vec<ErcWaiver>,
    #[serde(default)]
    pub review_pins: Vec<ReviewPin>,
}

fn default_revision() -> u64 {
    1
}

/// Named functional grouping within a Circuit that organizes Units by role (ADR-0002).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Block {
    pub id: Uuid,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Four fabrication classifications serving as the single source of truth for KiCad flags & BOM filtering.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AssemblyBucket {
    BasicSmd,
    ExtendedSmd,
    ManualTht,
    Dnp,
}

impl AssemblyBucket {
    pub fn label(self) -> &'static str {
        match self {
            Self::BasicSmd => "Basic SMD",
            Self::ExtendedSmd => "Extended SMD",
            Self::ManualTht => "Manual THT",
            Self::Dnp => "DNP",
        }
    }

    pub fn is_dnp(self) -> bool {
        matches!(self, Self::Dnp)
    }

    pub fn is_smd(self) -> bool {
        matches!(self, Self::BasicSmd | Self::ExtendedSmd)
    }
}

/// Single physical electronic item instantiated from a Symbol Definition, eagerly owning all of its Units.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Component {
    pub id: Uuid,
    pub refdes: String,
    pub value: String,
    pub symbol_id: String,
    pub footprint: String,
    pub assembly_bucket: AssemblyBucket,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lcsc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mpn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silkscreen: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default)]
    pub units: Vec<Unit>,
}

/// One functional sub-element of a Component (e.g. U1A..U1E) belonging to at most one Block.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Unit {
    pub id: Uuid,
    pub unit_number: u32,
    pub suffix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_id: Option<Uuid>,
    #[serde(default)]
    pub pins: Vec<Pin>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PinElectricalType {
    Input,
    Output,
    Bidirectional,
    TriState,
    Passive,
    Free,
    Unspecified,
    PowerIn,
    PowerOut,
    OpenCollector,
    OpenEmitter,
    NoConnect,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PinState {
    Floating,
    Connected { net_id: Uuid },
    NoConnect,
}

/// Electrical connection point on a Unit.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Pin {
    pub number: String,
    #[serde(default)]
    pub name: String,
    pub electrical_type: PinElectricalType,
    pub state: PinState,
}

/// Named electrical connection joining Pins across a Circuit.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Net {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub is_power_rail: bool,
    #[serde(default)]
    pub externally_driven: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net_class: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErcSeverity {
    Error,
    Warning,
    Info,
}

/// Computed finding produced on-demand by ERC.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct ErcDiagnostic {
    pub key: String,
    pub code: String,
    pub severity: ErcSeverity,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<Uuid>,
    #[serde(default)]
    pub waived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiver_rationale: Option<String>,
}

/// Persisted record excusing a specific ERC Diagnostic with an explicit rationale.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct ErcWaiver {
    pub id: Uuid,
    pub diagnostic_key: String,
    pub rationale: String,
    pub author: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewOwner {
    Human,
    Agent,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Open,
    Resolved,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewPinTarget {
    Circuit,
    Block { block_id: Uuid },
    Component { component_id: Uuid },
    Unit { component_id: Uuid, unit_id: Uuid },
    Pin { component_id: Uuid, unit_id: Uuid, pin_number: String },
    Net { net_id: Uuid },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct ReviewComment {
    pub author: String,
    pub owner: ReviewOwner,
    pub body: String,
}

/// Persisted, non-electrical discussion thread anchored to a semantic target in the Circuit.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct ReviewPin {
    pub id: Uuid,
    pub target: ReviewPinTarget,
    pub owner: ReviewOwner,
    pub status: ReviewStatus,
    pub title: String,
    #[serde(default)]
    pub comments: Vec<ReviewComment>,
}

/// Pre-baked minimal symbol catalog for throwaway prototypes (replaces full .kicad_sym parser on proto/base).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct SymbolCatalog {
    #[serde(default)]
    pub symbols: BTreeMap<String, SymbolDefinition>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct SymbolDefinition {
    pub lib_id: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends_from: Option<String>,
    pub units: Vec<SymbolUnitDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct SymbolUnitDef {
    pub unit_number: u32,
    pub suffix: String,
    pub pins: Vec<SymbolPinDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct SymbolPinDef {
    pub number: String,
    pub name: String,
    pub electrical_type: PinElectricalType,
}

/// Optional 2D visual arrangement of Units and Review Pins kept strictly separate from Circuit (ADR-0001).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct SheetLayout {
    #[serde(default = "default_sheet_paper")]
    pub paper: String,
    #[serde(default)]
    pub units: BTreeMap<Uuid, LayoutUnit>,
    #[serde(default)]
    pub review_pins: BTreeMap<Uuid, LayoutPoint>,
}

fn default_sheet_paper() -> String {
    "A3".to_string()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct LayoutUnit {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub rotation: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct LayoutPoint {
    pub x: f64,
    pub y: f64,
}

impl Circuit {
    pub fn find_block(&self, id_or_name: &str) -> Option<&Block> {
        if let Ok(uuid) = Uuid::parse_str(id_or_name) {
            return self.blocks.iter().find(|b| b.id == uuid);
        }
        self.blocks
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(id_or_name))
    }

    pub fn find_component(&self, id_or_refdes: &str) -> Option<&Component> {
        if let Ok(uuid) = Uuid::parse_str(id_or_refdes) {
            return self.components.iter().find(|c| c.id == uuid);
        }
        self.components
            .iter()
            .find(|c| c.refdes.eq_ignore_ascii_case(id_or_refdes))
    }

    pub fn find_component_mut(&mut self, id_or_refdes: &str) -> Option<&mut Component> {
        if let Ok(uuid) = Uuid::parse_str(id_or_refdes) {
            return self.components.iter_mut().find(|c| c.id == uuid);
        }
        self.components
            .iter_mut()
            .find(|c| c.refdes.eq_ignore_ascii_case(id_or_refdes))
    }

    pub fn find_net(&self, id_or_name: &str) -> Option<&Net> {
        if let Ok(uuid) = Uuid::parse_str(id_or_name) {
            return self.nets.iter().find(|n| n.id == uuid);
        }
        self.nets
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(id_or_name))
    }

    pub fn net_name(&self, net_id: Uuid) -> Option<&str> {
        self.nets
            .iter()
            .find(|n| n.id == net_id)
            .map(|n| n.name.as_str())
    }

    pub fn block_name(&self, block_id: Uuid) -> Option<&str> {
        self.blocks
            .iter()
            .find(|b| b.id == block_id)
            .map(|b| b.name.as_str())
    }

    pub fn is_review_pin_orphaned(&self, pin: &ReviewPin) -> bool {
        match &pin.target {
            ReviewPinTarget::Circuit => false,
            ReviewPinTarget::Block { block_id } => !self.blocks.iter().any(|b| b.id == *block_id),
            ReviewPinTarget::Component { component_id } => {
                !self.components.iter().any(|c| c.id == *component_id)
            }
            ReviewPinTarget::Unit {
                component_id,
                unit_id,
            } => !self.components.iter().any(|c| {
                c.id == *component_id && c.units.iter().any(|u| u.id == *unit_id)
            }),
            ReviewPinTarget::Pin {
                component_id,
                unit_id,
                pin_number,
            } => !self.components.iter().any(|c| {
                c.id == *component_id
                    && c.units.iter().any(|u| {
                        u.id == *unit_id && u.pins.iter().any(|p| p.number == *pin_number)
                    })
            }),
            ReviewPinTarget::Net { net_id } => !self.nets.iter().any(|n| n.id == *net_id),
        }
    }

    pub fn total_units(&self) -> usize {
        self.components.iter().map(|c| c.units.len()).sum()
    }

    pub fn total_pins(&self) -> usize {
        self.components
            .iter()
            .flat_map(|c| c.units.iter())
            .map(|u| u.pins.len())
            .sum()
    }
}
