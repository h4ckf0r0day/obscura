//! Keep CSS color components in their declared space until rasterization.
use color::{AlphaColor, ColorSpace, ColorSpaceTag as Space, DynamicColor, HueDirection, Srgb};

use super::{parse_color_for_scheme, split_top_commas};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Computed {
    value: DynamicColor,
    linear_p3: bool,
}

impl Computed {
    pub(super) fn parse(token: &str, dark: bool) -> Option<Self> {
        let computed = parse(token, dark, 0)?;
        computed
            .value
            .components
            .iter()
            .all(|v| v.is_finite())
            .then_some(computed)
    }

    // Display P3 uses the sRGB transfer curve. Store linear P3 components
    // unchanged during interpolation and only encode them when leaving P3.
    fn in_space(self, space: Space, linear_p3: bool) -> DynamicColor {
        let mut value = self.value;
        if self.linear_p3 {
            if linear_p3 {
                return value;
            }
            value = value.map(|r, g, b, a| {
                let [r, g, b] = Srgb::from_linear_srgb([r, g, b]);
                [r, g, b, a]
            });
        }
        value = value.convert(space);
        if linear_p3 {
            value = value.map(|r, g, b, a| {
                let [r, g, b] = Srgb::to_linear_srgb([r, g, b]);
                [r, g, b, a]
            });
        }
        value
    }

    pub(crate) fn rgba(self) -> [u8; 4] {
        self.in_space(Space::Srgb, false)
            .components
            .map(|v| (v.clamp(0., 1.) * 255.).round() as u8)
    }

    #[cfg(feature = "paint")]
    pub(crate) fn css(self) -> String {
        if self.linear_p3 {
            return self
                .value
                .to_string()
                .replacen("display-p3", "display-p3-linear", 1);
        }
        let color = match self.value.cs {
            Space::Hsl | Space::Hwb => self.value.convert(Space::Srgb),
            _ => self.value,
        };
        color.to_string()
    }
}

fn parse(input: &str, dark: bool, depth: usize) -> Option<Computed> {
    if depth > 32 {
        return None;
    }
    if let Some(body) = input.strip_prefix("color-mix(") {
        return mix(body.strip_suffix(')')?, dark, depth + 1);
    }
    if input.starts_with("light-dark(") || input.starts_with("var(") {
        let rgba = parse_color_for_scheme(input, dark)?;
        let color = AlphaColor::<Srgb>::new(rgba.map(|v| v as f32 / 255.));
        return Some(Computed {
            value: DynamicColor::from_alpha_color(color),
            linear_p3: false,
        });
    }
    let linear_p3 = input
        .strip_prefix("color(")
        .is_some_and(|args| args.split_ascii_whitespace().next() == Some("display-p3-linear"));
    let encoded;
    let input = if linear_p3 {
        encoded = input.replacen("display-p3-linear", "display-p3", 1);
        &encoded
    } else {
        input
    };
    let mut color = color::parse_color(input).ok()?;
    if !color.components.iter().all(|v| v.is_finite()) {
        return None;
    }
    if matches!(color.cs, Space::Lch | Space::Oklch) {
        color.components[2] = color.components[2].rem_euclid(360.);
    }
    Some(Computed {
        value: color,
        linear_p3,
    })
}

fn method(value: &str) -> Option<(Space, HueDirection, bool)> {
    let mut words = value.split_ascii_whitespace();
    if words.next()? != "in" {
        return None;
    }
    let name = words.next()?;
    let space = match name {
        "display-p3-linear" => Space::DisplayP3,
        "hsl" => Space::Hsl,
        "hwb" => Space::Hwb,
        "rec2020" => Space::Rec2020,
        other => other.parse().ok()?,
    };
    let direction = match words.next() {
        None => HueDirection::Shorter,
        Some(name)
            if matches!(space, Space::Hsl | Space::Hwb | Space::Lch | Space::Oklch)
                && words.next()? == "hue"
                && words.next().is_none() =>
        {
            match name {
                "shorter" => HueDirection::Shorter,
                "longer" => HueDirection::Longer,
                "increasing" => HueDirection::Increasing,
                "decreasing" => HueDirection::Decreasing,
                _ => return None,
            }
        }
        _ => return None,
    };
    Some((space, direction, name == "display-p3-linear"))
}

fn stop(token: &str) -> Option<(&str, Option<f32>)> {
    let token = token.trim();
    let weight = |s: &str| {
        let p = s.strip_suffix('%')?.parse::<f32>().ok()?;
        (0.0..=100.0).contains(&p).then_some(p / 100.)
    };
    if let Some((head, rest)) = token.split_once(char::is_whitespace) {
        if head.ends_with('%') {
            return Some((rest.trim_start(), Some(weight(head)?)));
        }
    }
    if token.ends_with('%') {
        let (rest, tail) = token.rsplit_once(char::is_whitespace)?;
        return Some((rest.trim_end(), Some(weight(tail)?)));
    }
    Some((token, None))
}

fn mix(body: &str, dark: bool, depth: usize) -> Option<Computed> {
    let args = split_top_commas(body);
    let (space, direction, linear_p3, stops) =
        if args[0].split_ascii_whitespace().next() == Some("in") {
            let (space, direction, linear_p3) = method(args[0])?;
            (space, direction, linear_p3, &args[1..])
        } else {
            (Space::Oklab, HueDirection::Shorter, false, &args[..])
        };
    let mut specified = 0.;
    let mut omitted = 0;
    let mut colors = Vec::with_capacity(stops.len());
    for token in stops {
        let (value, weight) = stop(token)?;
        if let Some(p) = weight {
            specified += p;
        } else {
            omitted += 1;
        }
        colors.push((parse(value, dark, depth)?, weight));
    }
    // Omitted percentages share the remainder. Retain the unnormalized
    // total so that e.g. two 25% stops produce half opacity.
    let share = (1.0 - specified).max(0.) / omitted.max(1) as f32;
    let mut iter = colors.into_iter();
    let (first, weight) = iter.next()?;
    let mut total = weight.unwrap_or(share);
    let mut result = first.in_space(space, linear_p3);
    result.flags.discard_name();
    for (next, weight) in iter {
        let p = weight.unwrap_or(share);
        total += p;
        let t = if total == 0. { 0.5 } else { p / total };
        let mut next = next.in_space(space, linear_p3);
        // A borrowed alpha participates in premultiplication. Merely copying
        // the channel leaves the missing flag set and skips that step.
        let missing = result.flags.missing().contains(3);
        if missing != next.flags.missing().contains(3) {
            let (target, source) = if missing {
                (&mut result, &next)
            } else {
                (&mut next, &result)
            };
            target.components[3] = source.components[3];
            target
                .flags
                .set_missing(target.flags.missing() & !color::Missing::single(3));
        }
        result = result.interpolate(next, space, direction).eval(t);
    }
    if matches!(space, Space::Oklch | Space::Lch) {
        result.components[2] = result.components[2].rem_euclid(360.);
    }
    Some(Computed {
        value: result.multiply_alpha(total.min(1.)),
        linear_p3,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_requested_space_before_rounding_for_paint() {
        let rgba = |s| Computed::parse(s, false).unwrap().rgba();
        assert_eq!(
            rgba("color-mix(in srgb-linear, black, white)"),
            [188, 188, 188, 255]
        );
        assert_eq!(
            rgba("color-mix(in srgb, black, white)"),
            [128, 128, 128, 255]
        );
        assert_eq!(
            rgba("color-mix(in srgb, 25% color(srgb 1 0 0 / 0.5), blue 25%)"),
            [85, 0, 170, 96]
        );
        assert_eq!(
            rgba("color-mix(in srgb, color(srgb none 0 1), red)"),
            [255, 0, 128, 255]
        );
        assert_eq!(
            rgba("color-mix(in hsl longer hue, red, blue)"),
            [0, 255, 0, 255]
        );
    }

    #[test]
    fn rejected_mix_preserves_the_previous_cascade_winner() {
        for prop in ["background", "background-color"] {
            let declarations = format!(
                "color:red;color:color-mix(in invalid, red, blue);\
                 background-color:blue;{prop}:color-mix(in srgb, blue 180%, red)"
            );
            let style = super::super::compute_style("div", Some(&declarations));
            assert_eq!(style.color, Some([255, 0, 0, 255]));
            assert_eq!(style.background_color, Some([0, 0, 255, 255]));
        }
    }

    #[test]
    fn linear_p3_preserves_components_through_nested_mixes() {
        let gray = "color(display-p3-linear 0.5 0.5 0.5)";
        let mixed = "color-mix(in display-p3-linear, black, white)";
        for input in [gray, mixed] {
            let value = Computed::parse(input, false).unwrap();
            assert_eq!(value.rgba(), [188, 188, 188, 255]);
            #[cfg(feature = "paint")]
            assert_eq!(value.css(), gray);
        }
        let nested = format!("color-mix(in srgb, {mixed}, black)");
        assert_eq!(
            Computed::parse(&nested, false).unwrap().rgba(),
            [94, 94, 94, 255]
        );
        let direct = format!("color-mix(in display-p3-linear, {gray}, {mixed})");
        assert_eq!(
            Computed::parse(&direct, false).unwrap().rgba(),
            [188, 188, 188, 255]
        );
    }

    #[test]
    fn borrowed_alpha_is_applied_before_interpolation() {
        for (a, b) in [("none", "0.5"), ("0.5", "none")] {
            let css = format!("color-mix(in srgb, rgb(0 128 0 / {a}), rgb(0 128 0 / {b}))");
            assert_eq!(
                Computed::parse(&css, false).unwrap().rgba(),
                [0, 128, 0, 128]
            );
        }
    }

    #[test]
    fn malformed_mixes_do_not_produce_color() {
        for s in [
            "color-mix(in foo, red, blue)",
            "color-mix(in srgb longer hue, red, blue)",
            "color-mix(in srgb, blue, red 150%)",
            "color-mix(in hsl, red, )",
            "color-mix(in srgb, 20% red 40%, blue)",
            "color-mix(in srgb, blue, red",
        ] {
            assert!(Computed::parse(s, false).is_none(), "{s}");
        }
    }
}
