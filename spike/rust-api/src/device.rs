//! Device identity, ported from `device_brand`, `device_oem_family` and
//! `device_rom_info` in `uraam.sh`.
//!
//! Detection is advisory: an unknown OEM stays `unknown`, and an unknown ROM
//! stays `Unknown ROM` rather than being guessed from the OEM. The
//! Debian-installed DMI fallback of `device_brand` is host-specific and not
//! part of the Android API contract; when no property is available the model
//! is `Unknown device`.

/// `CURRENT_MODEL`: capitalized manufacturer, model and Android version.
pub fn device_model<F: Fn(&str) -> String>(getprop: F) -> String {
    let brand = getprop("ro.product.manufacturer");
    let model = getprop("ro.product.model");
    let android_version = getprop("ro.build.version.release");
    if !brand.is_empty() || !model.is_empty() {
        let mut current = format!("{} {}", capitalize_first(&brand), model);
        if !android_version.is_empty() {
            current.push_str(&format!(" (Android {android_version})"));
        }
        current
    } else {
        "Unknown device".to_owned()
    }
}

/// Conservative OEM family from manufacturer and brand.
pub fn oem_family<F: Fn(&str) -> String>(getprop: F) -> String {
    let identity = format!(
        "{} {}",
        getprop("ro.product.manufacturer"),
        getprop("ro.product.brand")
    )
    .to_lowercase();
    let family = if identity.contains("samsung") {
        "samsung"
    } else if identity.contains("xiaomi") || identity.contains("redmi") || identity.contains("poco")
    {
        "xiaomi"
    } else if identity.contains("google") || identity.contains("pixel") {
        "google"
    } else if identity.contains("oneplus") {
        "oneplus"
    } else if identity.contains("oppo")
        || identity.contains("realme")
        || identity.contains("heytap")
    {
        "oppo"
    } else if identity.contains("motorola") || identity.contains("moto") {
        "motorola"
    } else if identity.contains("huawei") {
        "huawei"
    } else if identity.contains("honor") {
        "honor"
    } else if identity.contains("asus") {
        "asus"
    } else if identity.contains("sony") {
        "sony"
    } else if identity.contains("lenovo") {
        "lenovo"
    } else if identity.contains("nothing") {
        "nothing"
    } else if identity.contains("blackview") {
        "blackview"
    } else if identity.contains("tecno")
        || identity.contains("infinix")
        || identity.contains("transsion")
    {
        "transsion"
    } else if identity.contains("vivo") || identity.contains("iqoo") {
        "vivo"
    } else if identity.contains("zte")
        || identity.contains("nubia")
        || identity.contains("redmagic")
    {
        "zte"
    } else {
        "unknown"
    };
    family.to_owned()
}

/// `(rom name, rom version)` exactly as the engine's `device_rom_info`
/// prints `name|version`.
pub fn rom_info<F: Fn(&str) -> String>(getprop: F) -> (String, String) {
    let family = oem_family(&getprop);
    let oneui = getprop("ro.build.version.oneui");
    let miui = getprop("ro.miui.ui.version.name");
    let hyperos = getprop("ro.mi.os.version.name");
    let oxygen = getprop("ro.oxygen.version");
    let color = getprop("ro.build.version.opporom");
    let realme = getprop("ro.build.version.realmeui");
    let emui = getprop("ro.build.version.emui");
    let harmony = getprop("hw_sc.build.platform.version");
    let magic = getprop("ro.build.version.magic");
    let zen = getprop("ro.build.version.zenui");
    let myux = getprop("ro.build.version.myux");
    let funtouch = getprop("ro.vivo.os.version");
    let originos = getprop("ro.vivo.os.name");
    let lineage = getprop("ro.lineage.version");
    let nothing = getprop("ro.nothing.version");
    let android_version = getprop("ro.build.version.release");

    let mut rom = "Unknown ROM".to_owned();
    let mut version = String::new();
    match family.as_str() {
        "samsung" => {
            if !oneui.is_empty() {
                rom = "One UI".to_owned();
                version = oneui;
            }
        }
        "xiaomi" => {
            if !hyperos.is_empty() {
                rom = "HyperOS".to_owned();
                version = hyperos;
            } else if !miui.is_empty() {
                rom = "MIUI".to_owned();
                version = miui;
            }
        }
        "oneplus" => {
            if !oxygen.is_empty() {
                rom = "OxygenOS".to_owned();
                version = oxygen;
            }
        }
        "oppo" => {
            if !realme.is_empty() {
                rom = "realme UI".to_owned();
                version = realme;
            } else if !color.is_empty() {
                rom = "ColorOS".to_owned();
                version = color;
            }
        }
        "huawei" => {
            if !harmony.is_empty() {
                rom = "HarmonyOS".to_owned();
                version = harmony;
            } else if !emui.is_empty() {
                rom = "EMUI".to_owned();
                version = emui;
            }
        }
        "honor" => {
            if !magic.is_empty() {
                rom = "MagicOS".to_owned();
                version = magic;
            }
        }
        "asus" => {
            if !zen.is_empty() {
                rom = "ZenUI".to_owned();
                version = zen;
            }
        }
        "motorola" => {
            if !myux.is_empty() {
                rom = "My UX".to_owned();
                version = myux;
            }
        }
        "vivo" => {
            if !originos.is_empty() {
                rom = "OriginOS".to_owned();
                version = originos;
            } else if !funtouch.is_empty() {
                rom = "Funtouch OS".to_owned();
                version = funtouch;
            }
        }
        "google" => {
            rom = "Pixel Android".to_owned();
        }
        "nothing" if !nothing.is_empty() => {
            rom = "Nothing OS".to_owned();
            version = nothing;
        }
        _ => {}
    }
    if !lineage.is_empty() {
        rom = "LineageOS".to_owned();
        version = lineage;
    }
    if version.is_empty() {
        version = android_version;
    }
    if version.is_empty() {
        version = "unknown version".to_owned();
    }
    (rom, version)
}

/// Bash `${value^}`: uppercase only the first character.
fn capitalize_first(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    struct Props(BTreeMap<String, String>);

    impl Props {
        fn get(&self, key: &str) -> String {
            self.0.get(key).cloned().unwrap_or_default()
        }
    }

    fn props(pairs: &[(&str, &str)]) -> Props {
        Props(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn model_is_capitalized_and_carries_the_android_version() {
        let getprop = props(&[
            ("ro.product.manufacturer", "samsung"),
            ("ro.product.model", "SM-S926B"),
            ("ro.build.version.release", "16"),
        ]);
        assert_eq!(
            device_model(|k| getprop.get(k)),
            "Samsung SM-S926B (Android 16)"
        );
    }

    #[test]
    fn model_without_properties_is_unknown() {
        let empty = props(&[]);
        assert_eq!(device_model(|k| empty.get(k)), "Unknown device");
    }

    #[test]
    fn empty_brand_keeps_the_bash_leading_space() {
        let getprop = props(&[("ro.product.model", "X")]);
        assert_eq!(device_model(|k| getprop.get(k)), " X");
    }

    #[test]
    fn oem_matrix_matches_the_engine() {
        for (manufacturer, brand, expected) in [
            ("Samsung", "samsung", "samsung"),
            ("Xiaomi", "Redmi", "xiaomi"),
            ("Google", "google", "google"),
            ("OnePlus", "OnePlus", "oneplus"),
            ("OPPO", "OPPO", "oppo"),
            ("Motorola", "motorola", "motorola"),
            ("HUAWEI", "HONOR", "huawei"),
            ("HONOR", "HONOR", "honor"),
            ("ASUS", "ASUS", "asus"),
            ("Sony", "Sony", "sony"),
            ("Lenovo", "Lenovo", "lenovo"),
            ("Nothing", "Nothing", "nothing"),
            ("Blackview", "Blackview", "blackview"),
            ("TECNO", "TECNO", "transsion"),
            ("vivo", "iQOO", "vivo"),
            ("ZTE", "nubia", "zte"),
            ("Acme", "Acme", "unknown"),
        ] {
            let getprop = props(&[
                ("ro.product.manufacturer", manufacturer),
                ("ro.product.brand", brand),
            ]);
            assert_eq!(
                oem_family(|k| getprop.get(k)),
                expected,
                "{manufacturer}/{brand}"
            );
        }
    }

    #[test]
    fn rom_matrix_matches_the_engine() {
        type PropCase = (
            &'static [(&'static str, &'static str)],
            &'static str,
            &'static str,
        );
        let cases: &[PropCase] = &[
            (
                &[
                    ("ro.product.manufacturer", "Samsung"),
                    ("ro.product.brand", "samsung"),
                    ("ro.build.version.oneui", "6.1"),
                    ("ro.build.version.release", "8.1"),
                ],
                "One UI",
                "6.1",
            ),
            (
                &[
                    ("ro.product.manufacturer", "Google"),
                    ("ro.product.brand", "google"),
                    ("ro.build.version.release", "14"),
                ],
                "Pixel Android",
                "14",
            ),
            (
                &[
                    ("ro.product.manufacturer", "Xiaomi"),
                    ("ro.product.brand", "Redmi"),
                    ("ro.mi.os.version.name", "1.0"),
                ],
                "HyperOS",
                "1.0",
            ),
            (
                &[
                    ("ro.product.manufacturer", "OPPO"),
                    ("ro.product.brand", "OPPO"),
                    ("ro.build.version.opporom", "14"),
                ],
                "ColorOS",
                "14",
            ),
            (
                &[
                    ("ro.product.manufacturer", "Motorola"),
                    ("ro.product.brand", "motorola"),
                    ("ro.build.version.myux", "5"),
                ],
                "My UX",
                "5",
            ),
            (
                &[
                    ("ro.product.manufacturer", "Acme"),
                    ("ro.product.brand", "Acme"),
                    ("ro.build.version.release", "13"),
                ],
                "Unknown ROM",
                "13",
            ),
            (&[], "Unknown ROM", "unknown version"),
        ];
        for (pairs, expected_rom, expected_version) in cases {
            let getprop = props(pairs);
            let (rom, version) = rom_info(|k| getprop.get(k));
            assert_eq!(
                (rom.as_str(), version.as_str()),
                (*expected_rom, *expected_version)
            );
        }
    }

    #[test]
    fn lineage_overrides_every_other_rom() {
        let getprop = props(&[
            ("ro.product.manufacturer", "Google"),
            ("ro.product.brand", "google"),
            ("ro.build.version.release", "15"),
            ("ro.lineage.version", "22.1"),
        ]);
        assert_eq!(
            rom_info(|k| getprop.get(k)),
            ("LineageOS".to_owned(), "22.1".to_owned())
        );
    }
}
