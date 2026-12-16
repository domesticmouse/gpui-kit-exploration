use crate::model::{
    AssemblyBucket, Block, Circuit, Component, LayoutPoint, LayoutUnit, Net, Pin,
    PinElectricalType, PinState, ReviewComment, ReviewOwner, ReviewPin, ReviewPinTarget,
    ReviewStatus, SheetLayout, SymbolCatalog, SymbolDefinition, SymbolPinDef, SymbolUnitDef, Unit,
};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

const FIXTURE_NS: Uuid = Uuid::from_u128(0x6b2f_4e1a_9c3d_4f0b_a812_5e90_1234_5678);

fn det_id(tag: &str) -> Uuid {
    Uuid::new_v5(&FIXTURE_NS, tag.as_bytes())
}

/// Build the canonical 35-part Envelope Follower U1 Front-End Slice benchmark fixture
/// (Circuit + pre-baked SymbolCatalog + optional SheetLayout).
pub fn build_envelope_follower_u1_fixture() -> (Circuit, SymbolCatalog, SheetLayout) {
    let symbols = build_symbol_catalog();

    // 5 functional blocks
    let block_defs = [
        ("power_supply", "Eurorack ±12V power entry, Schottky polarity protection, RC filter, and U1 decoupling"),
        ("input_preamp", "AC-coupled ×2.00 non-inverting input preamp with 100k gain attenuator (U1A)"),
        ("precision_fwr", "Precision full-wave rectifier using BAT54S dual Schottky and matched 0.1% resistors (U1B, U1C)"),
        ("rect_output", "Unity-gain output buffer (U1D) driving 1k protection resistor and RECT OUT jack"),
        ("test_points", "DNP bring-up test points for rails and key analog nodes"),
    ];
    let mut blocks = Vec::new();
    let mut block_ids = HashMap::new();
    for (name, desc) in block_defs {
        let id = det_id(&format!("block:{name}"));
        block_ids.insert(name, id);
        blocks.push(Block {
            id,
            name: name.to_string(),
            parent_id: None,
            description: Some(desc.to_string()),
        });
    }

    // Nets (power rails + signal nets)
    // Note: `-12V` intentionally has `externally_driven: false` to seed an UNDRIVEN_POWER_RAIL ERC Error.
    let net_defs: &[(&str, bool, bool, Option<&str>)] = &[
        ("+12V", true, true, Some("Power")),
        ("-12V", true, false, Some("Power")),
        ("GND", true, true, Some("Power")),
        ("+12V_RAW", false, false, Some("Power")),
        ("-12V_RAW", false, false, Some("Power")),
        ("+12V_PROT", false, false, Some("Power")),
        ("-12V_PROT", false, false, Some("Power")),
        ("AUDIO_IN", false, false, None),
        ("IN_AC", false, false, None),
        ("IN_ATTEN", false, false, None),
        ("IN_WIPER", false, false, None),
        ("U1A_IN_P", false, false, None),
        ("U1A_IN_N", false, false, None),
        ("PRE", false, false, None),
        ("U1B_IN_N", false, false, None),
        ("U1B_OUT", false, false, None),
        ("FWR_D_MID", false, false, None),
        ("FWR_HALF", false, false, None),
        ("FWR_SUM_HALF", false, false, None),
        ("U1C_IN_N", false, false, None),
        ("RECT_RAW", false, false, None),
        ("RECT", false, false, None),
        ("RECT_JACK", false, false, None),
    ];

    let mut nets = Vec::new();
    let mut net_ids = HashMap::new();
    for &(name, is_power_rail, externally_driven, net_class) in net_defs {
        let id = det_id(&format!("net:{name}"));
        net_ids.insert(name, id);
        nets.push(Net {
            id,
            name: name.to_string(),
            is_power_rail,
            externally_driven,
            net_class: net_class.map(str::to_string),
        });
    }

    let conn = |net_name: &str| PinState::Connected {
        net_id: *net_ids.get(net_name).expect("valid net name"),
    };

    let mut components = Vec::new();
    let mut layout_units = BTreeMap::new();

    // 1. Multi-unit IC: U1 (TL074HIDR, 5 units split across 4 blocks)
    {
        let sym = symbols
            .symbols
            .get("Amplifier_Operational:TL074")
            .expect("TL074 symbol");
        let u1_id = det_id("comp:U1");
        let unit_assignments: &[(u32, &str, &[(&str, PinState)], (f64, f64))] = &[
            (
                1,
                "input_preamp",
                &[
                    ("1", conn("PRE")),
                    ("2", conn("U1A_IN_N")),
                    ("3", conn("U1A_IN_P")),
                ],
                (440.0, 220.0),
            ),
            (
                2,
                "precision_fwr",
                &[
                    ("5", conn("GND")),
                    ("6", conn("U1B_IN_N")),
                    ("7", conn("U1B_OUT")),
                ],
                (700.0, 200.0),
            ),
            (
                3,
                "precision_fwr",
                &[
                    ("8", conn("RECT_RAW")),
                    ("9", conn("U1C_IN_N")),
                    ("10", conn("GND")),
                ],
                (860.0, 260.0),
            ),
            (
                4,
                "rect_output",
                &[
                    ("12", conn("RECT_RAW")),
                    ("13", conn("RECT")),
                    ("14", conn("RECT")),
                ],
                (1080.0, 240.0),
            ),
            (
                5,
                "power_supply",
                &[("4", conn("+12V")), ("11", conn("-12V"))],
                (200.0, 320.0),
            ),
        ];

        let mut units = Vec::new();
        for (unit_num, blk, pin_map, pos) in unit_assignments {
            let udef = sym
                .units
                .iter()
                .find(|u| u.unit_number == *unit_num)
                .expect("unit def");
            let uid = det_id(&format!("unit:U1:{unit_num}"));
            let pins = udef
                .pins
                .iter()
                .map(|pdef| {
                    let state = pin_map
                        .iter()
                        .find(|(n, _)| *n == pdef.number)
                        .map(|(_, st)| st.clone())
                        .unwrap_or(PinState::Floating);
                    Pin {
                        number: pdef.number.clone(),
                        name: pdef.name.clone(),
                        electrical_type: pdef.electrical_type,
                        state,
                    }
                })
                .collect();
            units.push(Unit {
                id: uid,
                unit_number: *unit_num,
                suffix: udef.suffix.clone(),
                block_id: Some(*block_ids.get(blk).expect("block")),
                pins,
            });
            layout_units.insert(
                uid,
                LayoutUnit {
                    x: pos.0,
                    y: pos.1,
                    rotation: 0.0,
                },
            );
        }

        components.push(Component {
            id: u1_id,
            refdes: "U1".to_string(),
            value: "TL074HIDR".to_string(),
            symbol_id: "Amplifier_Operational:TL074".to_string(),
            footprint: "Package_SO:SOIC-14_3.9x8.7mm_P1.27mm".to_string(),
            assembly_bucket: AssemblyBucket::ExtendedSmd,
            lcsc: Some("C2878713".to_string()),
            mpn: Some("TL074HIDR".to_string()),
            manufacturer: Some("Texas Instruments".to_string()),
            silkscreen: Some("U1".to_string()),
            notes: Some("Quad JFET-input op-amp; 5-unit symbol extending LM2902".to_string()),
            units,
        });
    }

    #[allow(clippy::too_many_arguments)]
    let mut add_single = |refdes: &str,
                          value: &str,
                          symbol_id: &str,
                          footprint: &str,
                          bucket: AssemblyBucket,
                          lcsc: Option<&str>,
                          mpn: Option<&str>,
                          block: &str,
                          pin_nets: &[(&str, PinState)],
                          pos: (f64, f64)| {
        let sym = symbols.symbols.get(symbol_id).expect("symbol exists");
        let unit_def = &sym.units[0];
        let comp_id = det_id(&format!("comp:{refdes}"));
        let unit_id = det_id(&format!("unit:{refdes}:1"));

        let pins = unit_def
            .pins
            .iter()
            .map(|pdef| {
                let state = pin_nets
                    .iter()
                    .find(|(num, _)| *num == pdef.number)
                    .map(|(_, st)| st.clone())
                    .unwrap_or(PinState::Floating);
                Pin {
                    number: pdef.number.clone(),
                    name: pdef.name.clone(),
                    electrical_type: pdef.electrical_type,
                    state,
                }
            })
            .collect();

        components.push(Component {
            id: comp_id,
            refdes: refdes.to_string(),
            value: value.to_string(),
            symbol_id: symbol_id.to_string(),
            footprint: footprint.to_string(),
            assembly_bucket: bucket,
            lcsc: lcsc.map(str::to_string),
            mpn: mpn.map(str::to_string),
            manufacturer: None,
            silkscreen: Some(refdes.to_string()),
            notes: None,
            units: vec![Unit {
                id: unit_id,
                unit_number: 1,
                suffix: String::new(),
                block_id: Some(*block_ids.get(block).expect("block exists")),
                pins,
            }],
        });

        layout_units.insert(
            unit_id,
            LayoutUnit {
                x: pos.0,
                y: pos.1,
                rotation: 0.0,
            },
        );
    };

    // 2. power_supply (9 components)
    add_single(
        "J_PWR",
        "Eurorack 2x5",
        "Connector_Generic:Conn_02x05_Odd_Even",
        "Connector_IDC:IDC-Header_2x05_P2.54mm_Vertical",
        AssemblyBucket::ManualTht,
        None,
        Some("DC3-10P"),
        "power_supply",
        &[
            ("1", conn("-12V_RAW")),
            ("2", conn("-12V_RAW")),
            ("3", conn("GND")),
            ("4", conn("GND")),
            ("5", conn("GND")),
            ("6", conn("GND")),
            ("7", conn("GND")),
            ("8", conn("GND")),
            ("9", conn("+12V_RAW")),
            ("10", conn("+12V_RAW")),
        ],
        (60.0, 120.0),
    );
    add_single(
        "D1",
        "B5819W",
        "Device:D_Schottky",
        "Diode_SMD:D_SOD-123",
        AssemblyBucket::BasicSmd,
        Some("C8598"),
        Some("B5819W"),
        "power_supply",
        &[("1", conn("+12V_PROT")), ("2", conn("+12V_RAW"))],
        (150.0, 90.0),
    );
    add_single(
        "D2",
        "B5819W",
        "Device:D_Schottky",
        "Diode_SMD:D_SOD-123",
        AssemblyBucket::BasicSmd,
        Some("C8598"),
        Some("B5819W"),
        "power_supply",
        &[("1", conn("-12V_RAW")), ("2", conn("-12V_PROT"))],
        (150.0, 160.0),
    );
    add_single(
        "R1",
        "10R",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::BasicSmd,
        Some("C22859"),
        Some("0603WAF100JT5E"),
        "power_supply",
        &[("1", conn("+12V_PROT")), ("2", conn("+12V"))],
        (230.0, 90.0),
    );
    add_single(
        "R2",
        "10R",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::BasicSmd,
        Some("C22859"),
        Some("0603WAF100JT5E"),
        "power_supply",
        &[("1", conn("-12V_PROT")), ("2", conn("-12V"))],
        (230.0, 160.0),
    );
    add_single(
        "C1",
        "47uF 35V",
        "Device:C_Polarized",
        "Capacitor_THT:CP_Radial_D6.3mm_P2.50mm",
        AssemblyBucket::ManualTht,
        None,
        Some("UVR1V470MED"),
        "power_supply",
        &[("1", conn("+12V")), ("2", conn("GND"))],
        (100.0, 240.0),
    );
    add_single(
        "C2",
        "47uF 35V",
        "Device:C_Polarized",
        "Capacitor_THT:CP_Radial_D6.3mm_P2.50mm",
        AssemblyBucket::ManualTht,
        None,
        Some("UVR1V470MED"),
        "power_supply",
        &[("1", conn("GND")), ("2", conn("-12V"))], // Inverted negative-rail polarity
        (170.0, 240.0),
    );
    add_single(
        "C3",
        "100nF",
        "Device:C",
        "Capacitor_SMD:C_0603_1608Metric",
        AssemblyBucket::BasicSmd,
        Some("C14663"),
        Some("CL10B104KB8NNNC"),
        "power_supply",
        &[("1", conn("+12V")), ("2", conn("GND"))],
        (100.0, 320.0),
    );
    add_single(
        "C4",
        "100nF",
        "Device:C",
        "Capacitor_SMD:C_0603_1608Metric",
        AssemblyBucket::BasicSmd,
        Some("C14663"),
        Some("CL10B104KB8NNNC"),
        "power_supply",
        &[("1", conn("-12V")), ("2", conn("GND"))],
        (270.0, 320.0),
    );

    // 3. input_preamp (10 components)
    add_single(
        "J1",
        "AUDIO IN",
        "Connector_Audio:AudioJack2_SwitchT",
        "Connector_Audio:Jack_3.5mm_QingPu_WQP-PJ398SM_Vertical",
        AssemblyBucket::ManualTht,
        None,
        Some("WQP-PJ398SM"),
        "input_preamp",
        &[("S", conn("GND")), ("T", conn("AUDIO_IN")), ("TN", conn("GND"))],
        (340.0, 120.0),
    );
    add_single(
        "C7",
        "1uF film",
        "Device:C",
        "Capacitor_THT:C_Rect_L7.2mm_W2.5mm_P5.00mm_FKS2_FKP2_MKS2_MKP2",
        AssemblyBucket::ManualTht,
        None,
        Some("MKS2C041001A00KSSD"),
        "input_preamp",
        &[("1", conn("AUDIO_IN")), ("2", conn("IN_AC"))],
        (410.0, 120.0),
    );
    add_single(
        "R3",
        "100k",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::BasicSmd,
        Some("C25803"),
        Some("0603WAF1003T5E"),
        "input_preamp",
        &[("1", conn("IN_AC")), ("2", conn("GND"))],
        (480.0, 120.0),
    );
    add_single(
        "R4",
        "10k",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::BasicSmd,
        Some("C25804"),
        Some("0603WAF1002T5E"),
        "input_preamp",
        &[("1", conn("IN_AC")), ("2", conn("IN_ATTEN"))],
        (540.0, 120.0),
    );
    add_single(
        "RV1",
        "100k GAIN",
        "Device:R_Potentiometer",
        "Potentiometer_THT:Potentiometer_Alpha_RD901F-40-00D_Single_Vertical",
        AssemblyBucket::ManualTht,
        None,
        Some("RD901F-40-15F-B100K"),
        "input_preamp",
        &[("1", conn("GND")), ("2", conn("IN_WIPER")), ("3", conn("IN_ATTEN"))],
        (340.0, 220.0),
    );
    add_single(
        "R5",
        "10k 0.1%",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::ExtendedSmd,
        Some("C95204"),
        Some("RT0603BRD0710KL"),
        "input_preamp",
        &[("1", conn("IN_WIPER")), ("2", conn("U1A_IN_P"))],
        (390.0, 220.0),
    );
    add_single(
        "C8",
        "100pF",
        "Device:C",
        "Capacitor_SMD:C_0603_1608Metric",
        AssemblyBucket::BasicSmd,
        Some("C14858"),
        Some("CL10C101JB8NNNC"),
        "input_preamp",
        &[("1", conn("U1A_IN_P")), ("2", conn("GND"))],
        (390.0, 300.0),
    );
    add_single(
        "R6",
        "10k 0.1%",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::ExtendedSmd,
        Some("C95204"),
        Some("RT0603BRD0710KL"),
        "input_preamp",
        &[("1", conn("U1A_IN_N")), ("2", conn("GND"))],
        (460.0, 300.0),
    );
    add_single(
        "R7",
        "10k 0.1%",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::ExtendedSmd,
        Some("C95204"),
        Some("RT0603BRD0710KL"),
        "input_preamp",
        &[("1", conn("PRE")), ("2", conn("U1A_IN_N"))],
        (520.0, 220.0),
    );
    add_single(
        "C9",
        "22pF",
        "Device:C",
        "Capacitor_SMD:C_0603_1608Metric",
        AssemblyBucket::BasicSmd,
        Some("C1653"),
        Some("CL10C220JB8NNNC"),
        "input_preamp",
        &[("1", conn("PRE")), ("2", conn("U1A_IN_N"))],
        (520.0, 300.0),
    );

    // 4. precision_fwr (8 components)
    add_single(
        "D3",
        "BAT54S",
        "Diode:BAT54S",
        "Package_TO_SOT_SMD:SOT-23",
        AssemblyBucket::ExtendedSmd,
        Some("C83935"),
        Some("BAT54S,215"),
        "precision_fwr",
        &[
            ("1", conn("FWR_D_MID")),
            ("2", conn("FWR_HALF")),
            ("3", conn("U1B_OUT")),
        ],
        (780.0, 160.0),
    );
    add_single(
        "R8",
        "10k 0.1%",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::ExtendedSmd,
        Some("C95204"),
        Some("RT0603BRD0710KL"),
        "precision_fwr",
        &[("1", conn("PRE")), ("2", conn("U1B_IN_N"))],
        (630.0, 180.0),
    );
    add_single(
        "R9",
        "10k 0.1%",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::ExtendedSmd,
        Some("C95204"),
        Some("RT0603BRD0710KL"),
        "precision_fwr",
        &[("1", conn("U1B_IN_N")), ("2", conn("FWR_HALF"))],
        (700.0, 120.0),
    );
    add_single(
        "R10",
        "10k 0.1%",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::ExtendedSmd,
        Some("C95204"),
        Some("RT0603BRD0710KL"),
        "precision_fwr",
        &[("1", conn("U1B_IN_N")), ("2", conn("FWR_D_MID"))],
        (700.0, 280.0),
    );
    add_single(
        "R11",
        "10k 0.1%",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::ExtendedSmd,
        Some("C95204"),
        Some("RT0603BRD0710KL"),
        "precision_fwr",
        &[("1", conn("PRE")), ("2", conn("U1C_IN_N"))],
        (780.0, 320.0),
    );
    add_single(
        "R12",
        "10k 0.1%",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::ExtendedSmd,
        Some("C95204"),
        Some("RT0603BRD0710KL"),
        "precision_fwr",
        &[("1", conn("FWR_HALF")), ("2", conn("FWR_SUM_HALF"))],
        (850.0, 160.0),
    );
    add_single(
        "R13",
        "10k 0.1%",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::ExtendedSmd,
        Some("C95204"),
        Some("RT0603BRD0710KL"),
        "precision_fwr",
        &[("1", conn("FWR_SUM_HALF")), ("2", conn("U1C_IN_N"))],
        (920.0, 160.0),
    );
    add_single(
        "R14",
        "10k 0.1%",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::ExtendedSmd,
        Some("C95204"),
        Some("RT0603BRD0710KL"),
        "precision_fwr",
        &[("1", conn("U1C_IN_N")), ("2", conn("RECT_RAW"))],
        (920.0, 280.0),
    );

    // 5. rect_output (2 components)
    add_single(
        "R15",
        "1k",
        "Device:R",
        "Resistor_SMD:R_0603_1608Metric",
        AssemblyBucket::BasicSmd,
        Some("C21190"),
        Some("0603WAF1001T5E"),
        "rect_output",
        &[("1", conn("RECT")), ("2", conn("RECT_JACK"))],
        (1170.0, 240.0),
    );
    add_single(
        "J2",
        "RECT OUT",
        "Connector_Audio:AudioJack2_SwitchT",
        "Connector_Audio:Jack_3.5mm_QingPu_WQP-PJ398SM_Vertical",
        AssemblyBucket::ManualTht,
        None,
        Some("WQP-PJ398SM"),
        "rect_output",
        &[
            ("S", conn("GND")),
            ("T", conn("RECT_JACK")),
            ("TN", PinState::NoConnect),
        ],
        (1250.0, 240.0),
    );

    // 6. test_points (5 DNP components; TP4.1 intentionally left Floating for seeded ERC + eval script!)
    add_single(
        "TP1",
        "TP_GND",
        "Connector:TestPoint",
        "TestPoint:TestPoint_THTPad_D1.0mm_Drill0.5mm",
        AssemblyBucket::Dnp,
        Some("C5199801"),
        None,
        "test_points",
        &[("1", conn("GND"))],
        (100.0, 440.0),
    );
    add_single(
        "TP2",
        "TP_+12V",
        "Connector:TestPoint",
        "TestPoint:TestPoint_THTPad_D1.0mm_Drill0.5mm",
        AssemblyBucket::Dnp,
        Some("C5199801"),
        None,
        "test_points",
        &[("1", conn("+12V"))],
        (200.0, 440.0),
    );
    add_single(
        "TP3",
        "TP_-12V",
        "Connector:TestPoint",
        "TestPoint:TestPoint_THTPad_D1.0mm_Drill0.5mm",
        AssemblyBucket::Dnp,
        Some("C5199801"),
        None,
        "test_points",
        &[("1", conn("-12V"))],
        (300.0, 440.0),
    );
    add_single(
        "TP4",
        "TP_PRE",
        "Connector:TestPoint",
        "TestPoint:TestPoint_THTPad_D1.0mm_Drill0.5mm",
        AssemblyBucket::Dnp,
        Some("C5199801"),
        None,
        "test_points",
        &[("1", PinState::Floating)], // Seeded FLOATING_PIN ERC diagnostic; wired by eval_cli_roundtrip.sh
        (480.0, 440.0),
    );
    add_single(
        "TP5",
        "TP_RECT",
        "Connector:TestPoint",
        "TestPoint:TestPoint_THTPad_D1.0mm_Drill0.5mm",
        AssemblyBucket::Dnp,
        Some("C5199801"),
        None,
        "test_points",
        &[("1", conn("RECT"))],
        (1100.0, 440.0),
    );

    // Seeded Review Pins (1 Human + 1 Agent)
    let rpin_c2_id = det_id("rpin:c2_polarity");
    let rpin_u1e_id = det_id("rpin:u1e_neg_rail");
    let review_pins = vec![
        ReviewPin {
            id: rpin_c2_id,
            target: ReviewPinTarget::Component {
                component_id: det_id("comp:C2"),
            },
            owner: ReviewOwner::Human,
            status: ReviewStatus::Open,
            title: "Verify C2 inverted negative-rail polarity".to_string(),
            comments: vec![ReviewComment {
                author: "brett".to_string(),
                owner: ReviewOwner::Human,
                body: "Double-check C2 pin 1 (+) is tied to GND and pin 2 (-) to -12V before KiCad handoff.".to_string(),
            }],
        },
        ReviewPin {
            id: rpin_u1e_id,
            target: ReviewPinTarget::Unit {
                component_id: det_id("comp:U1"),
                unit_id: det_id("unit:U1:5"),
            },
            owner: ReviewOwner::Agent,
            status: ReviewStatus::Open,
            title: "Confirm -12V PWR_FLAG external drive flag".to_string(),
            comments: vec![ReviewComment {
                author: "agy".to_string(),
                owner: ReviewOwner::Agent,
                body: "ERC flags -12V as undriven because J_PWR is passive. Mark -12V externally_driven or add a PWR_FLAG waiver.".to_string(),
            }],
        },
    ];

    let mut layout_review_pins = BTreeMap::new();
    layout_review_pins.insert(rpin_c2_id, LayoutPoint { x: 185.0, y: 225.0 });
    layout_review_pins.insert(rpin_u1e_id, LayoutPoint { x: 215.0, y: 305.0 });

    let circuit = Circuit {
        id: det_id("circuit:envelope_follower_u1"),
        name: "Envelope Follower U1 Front-End Slice".to_string(),
        revision: 1,
        blocks,
        components,
        nets,
        erc_waivers: Vec::new(),
        review_pins,
    };

    let layout = SheetLayout {
        paper: "A3".to_string(),
        units: layout_units,
        review_pins: layout_review_pins,
    };

    (circuit, symbols, layout)
}

fn build_symbol_catalog() -> SymbolCatalog {
    use PinElectricalType::*;
    let mut symbols = BTreeMap::new();

    let mut add = |lib_id: &str,
                   description: &str,
                   extends_from: Option<&str>,
                   units: Vec<SymbolUnitDef>| {
        symbols.insert(
            lib_id.to_string(),
            SymbolDefinition {
                lib_id: lib_id.to_string(),
                description: description.to_string(),
                extends_from: extends_from.map(str::to_string),
                units,
            },
        );
    };

    let pin = |num: &str, name: &str, ty: PinElectricalType| SymbolPinDef {
        number: num.to_string(),
        name: name.to_string(),
        electrical_type: ty,
    };

    add(
        "Amplifier_Operational:TL074",
        "Quad Low-Noise JFET-Input Operational Amplifiers, DIP-14/SOIC-14",
        Some("LM2902"),
        vec![
            SymbolUnitDef {
                unit_number: 1,
                suffix: "A".to_string(),
                pins: vec![
                    pin("1", "OUT", Output),
                    pin("2", "-", Input),
                    pin("3", "+", Input),
                ],
            },
            SymbolUnitDef {
                unit_number: 2,
                suffix: "B".to_string(),
                pins: vec![
                    pin("5", "+", Input),
                    pin("6", "-", Input),
                    pin("7", "OUT", Output),
                ],
            },
            SymbolUnitDef {
                unit_number: 3,
                suffix: "C".to_string(),
                pins: vec![
                    pin("8", "OUT", Output),
                    pin("9", "-", Input),
                    pin("10", "+", Input),
                ],
            },
            SymbolUnitDef {
                unit_number: 4,
                suffix: "D".to_string(),
                pins: vec![
                    pin("12", "+", Input),
                    pin("13", "-", Input),
                    pin("14", "OUT", Output),
                ],
            },
            SymbolUnitDef {
                unit_number: 5,
                suffix: "E".to_string(),
                pins: vec![pin("4", "V+", PowerIn), pin("11", "V-", PowerIn)],
            },
        ],
    );

    add(
        "Connector_Generic:Conn_02x05_Odd_Even",
        "Generic connector, double row, 02x05, odd/even pin numbering scheme",
        None,
        vec![SymbolUnitDef {
            unit_number: 1,
            suffix: String::new(),
            pins: (1..=10)
                .map(|i| pin(&i.to_string(), &format!("Pin_{i}"), Passive))
                .collect(),
        }],
    );

    add(
        "Device:D_Schottky",
        "Schottky diode",
        None,
        vec![SymbolUnitDef {
            unit_number: 1,
            suffix: String::new(),
            pins: vec![pin("1", "K", Passive), pin("2", "A", Passive)],
        }],
    );

    add(
        "Device:R",
        "Resistor",
        None,
        vec![SymbolUnitDef {
            unit_number: 1,
            suffix: String::new(),
            pins: vec![pin("1", "", Passive), pin("2", "", Passive)],
        }],
    );

    add(
        "Device:C",
        "Unpolarized capacitor",
        None,
        vec![SymbolUnitDef {
            unit_number: 1,
            suffix: String::new(),
            pins: vec![pin("1", "", Passive), pin("2", "", Passive)],
        }],
    );

    add(
        "Device:C_Polarized",
        "Polarized capacitor",
        None,
        vec![SymbolUnitDef {
            unit_number: 1,
            suffix: String::new(),
            pins: vec![pin("1", "+", Passive), pin("2", "-", Passive)],
        }],
    );

    add(
        "Connector_Audio:AudioJack2_SwitchT",
        "Audio Jack, 2 Poles (Mono / TS), Switched T Pole (Normalling)",
        None,
        vec![SymbolUnitDef {
            unit_number: 1,
            suffix: String::new(),
            pins: vec![
                pin("S", "Sleeve", Passive),
                pin("T", "Tip", Passive),
                pin("TN", "Tip_Norm", Passive),
            ],
        }],
    );

    add(
        "Device:R_Potentiometer",
        "Potentiometer",
        None,
        vec![SymbolUnitDef {
            unit_number: 1,
            suffix: String::new(),
            pins: vec![
                pin("1", "1", Passive),
                pin("2", "2", Passive),
                pin("3", "3", Passive),
            ],
        }],
    );

    add(
        "Diode:BAT54S",
        "Schottky barrier diode, series pair, SOT-23",
        None,
        vec![SymbolUnitDef {
            unit_number: 1,
            suffix: String::new(),
            pins: vec![
                pin("1", "A1", Passive),
                pin("2", "K2", Passive),
                pin("3", "K1/A2", Passive),
            ],
        }],
    );

    add(
        "Connector:TestPoint",
        "Test point",
        None,
        vec![SymbolUnitDef {
            unit_number: 1,
            suffix: String::new(),
            pins: vec![pin("1", "1", Passive)],
        }],
    );

    SymbolCatalog { symbols }
}
