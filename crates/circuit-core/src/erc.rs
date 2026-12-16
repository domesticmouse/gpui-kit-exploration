use crate::model::{
    Circuit, ErcDiagnostic, ErcSeverity, PinElectricalType, PinState,
};
use std::collections::HashMap;
use uuid::Uuid;

/// Run deterministic on-demand Electrical Rules Check (ERC) over a Circuit.
pub fn run_erc(circuit: &Circuit) -> Vec<ErcDiagnostic> {
    let mut diagnostics = Vec::new();
    let waivers: HashMap<&str, &str> = circuit
        .erc_waivers
        .iter()
        .map(|w| (w.diagnostic_key.as_str(), w.rationale.as_str()))
        .collect();

    let push_diag = |diags: &mut Vec<ErcDiagnostic>,
                     key: String,
                     code: &str,
                     severity: ErcSeverity,
                     message: String,
                     target_id: Option<Uuid>| {
        let waiver_rationale = waivers.get(key.as_str()).map(|s| (*s).to_string());
        let waived = waiver_rationale.is_some();
        diags.push(ErcDiagnostic {
            key,
            code: code.to_string(),
            severity,
            message,
            target_id,
            waived,
            waiver_rationale,
        });
    };

    // Track per-net pin electrical types for power-drive and output-conflict checks.
    let mut net_pins: HashMap<Uuid, Vec<(String, String, PinElectricalType)>> = HashMap::new();

    for comp in &circuit.components {
        // 1. Metadata checks
        if !comp.assembly_bucket.is_dnp() && comp.footprint.trim().is_empty() {
            push_diag(
                &mut diagnostics,
                format!("MISSING_FOOTPRINT:{}", comp.refdes),
                "MISSING_FOOTPRINT",
                ErcSeverity::Error,
                format!("Component {} has no footprint assigned", comp.refdes),
                Some(comp.id),
            );
        }
        if comp.assembly_bucket.is_smd()
            && comp
                .lcsc
                .as_deref()
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
        {
            push_diag(
                &mut diagnostics,
                format!("MISSING_LCSC:{}", comp.refdes),
                "MISSING_LCSC",
                ErcSeverity::Warning,
                format!(
                    "SMD component {} ({}) is missing an LCSC part number",
                    comp.refdes,
                    comp.assembly_bucket.label()
                ),
                Some(comp.id),
            );
        }

        // 2. Unit & Pin checks
        for unit in &comp.units {
            let unit_label = if comp.units.len() > 1 {
                format!("{}{}", comp.refdes, unit.suffix)
            } else {
                comp.refdes.clone()
            };

            if unit.block_id.is_none() {
                push_diag(
                    &mut diagnostics,
                    format!("UNASSIGNED_UNIT:{}:{}", comp.refdes, unit.unit_number),
                    "UNASSIGNED_UNIT",
                    ErcSeverity::Warning,
                    format!("Unit {} is not assigned to any Block", unit_label),
                    Some(unit.id),
                );
            }

            for pin in &unit.pins {
                match pin.state {
                    PinState::Floating => {
                        let severity = if comp.assembly_bucket.is_dnp() {
                            ErcSeverity::Warning
                        } else {
                            ErcSeverity::Error
                        };
                        push_diag(
                            &mut diagnostics,
                            format!("FLOATING_PIN:{}:{}", comp.refdes, pin.number),
                            "FLOATING_PIN",
                            severity,
                            format!(
                                "Pin {}.{} ({}) on {} is floating (connect to a Net or mark No-Connect)",
                                unit_label,
                                pin.number,
                                if pin.name.is_empty() { "~" } else { &pin.name },
                                comp.value
                            ),
                            Some(unit.id),
                        );
                    }
                    PinState::NoConnect => {}
                    PinState::Connected { net_id } => {
                        if circuit.net_name(net_id).is_none() {
                            push_diag(
                                &mut diagnostics,
                                format!("DANGLING_NET_REF:{}:{}", comp.refdes, pin.number),
                                "DANGLING_NET_REF",
                                ErcSeverity::Error,
                                format!(
                                    "Pin {}.{} references unknown net UUID {}",
                                    unit_label, pin.number, net_id
                                ),
                                Some(unit.id),
                            );
                        } else {
                            net_pins.entry(net_id).or_default().push((
                                unit_label.clone(),
                                pin.number.clone(),
                                pin.electrical_type,
                            ));
                        }
                    }
                }
            }
        }
    }

    // 3. Net-level checks (undriven power rails, conflicting outputs)
    for net in &circuit.nets {
        let attached = net_pins.get(&net.id).map(Vec::as_slice).unwrap_or(&[]);

        if net.is_power_rail && !net.externally_driven {
            let has_power_out = attached
                .iter()
                .any(|(_, _, ty)| matches!(ty, PinElectricalType::PowerOut));
            if !has_power_out {
                push_diag(
                    &mut diagnostics,
                    format!("UNDRIVEN_POWER_RAIL:{}", net.name),
                    "UNDRIVEN_POWER_RAIL",
                    ErcSeverity::Error,
                    format!(
                        "Power Rail '{}' has no PowerOut pin and is not marked externally_driven (needs PWR_FLAG)",
                        net.name
                    ),
                    Some(net.id),
                );
            }
        }

        let drivers: Vec<String> = attached
            .iter()
            .filter(|(_, _, ty)| {
                matches!(ty, PinElectricalType::Output | PinElectricalType::PowerOut)
            })
            .map(|(u, p, _)| format!("{u}.{p}"))
            .collect();
        if drivers.len() > 1 {
            push_diag(
                &mut diagnostics,
                format!("CONFLICTING_OUTPUTS:{}", net.name),
                "CONFLICTING_OUTPUTS",
                ErcSeverity::Error,
                format!(
                    "Net '{}' has multiple driving output pins: {}",
                    net.name,
                    drivers.join(", ")
                ),
                Some(net.id),
            );
        }
    }

    // 4. Orphaned Review Pins (info)
    for rpin in &circuit.review_pins {
        if circuit.is_review_pin_orphaned(rpin) {
            push_diag(
                &mut diagnostics,
                format!("ORPHANED_REVIEW_PIN:{}", rpin.id),
                "ORPHANED_REVIEW_PIN",
                ErcSeverity::Info,
                format!(
                    "Review Pin '{}' is orphaned (its semantic target was deleted)",
                    rpin.title
                ),
                Some(rpin.id),
            );
        }
    }

    diagnostics
}
