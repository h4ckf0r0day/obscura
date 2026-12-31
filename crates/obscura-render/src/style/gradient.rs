//! CSS Images interpolation syntax for single unprefixed gradients. Keep the
//! declared color space separate from the rasterizer's 8-bit sRGB stops.

use super::{
    find_matching_paren, parse_color, parse_css_angle, parse_radial_gradient_geometry,
    split_top_level, split_ws_paren,
};

#[cfg(feature = "paint")]
#[derive(Debug, Clone, Default)]
pub(crate) struct Syntax {
    pub positions: Option<super::position::Layers>,
    pub gradient: Option<Gradient>,
    pub color: Option<super::mix::Computed>,
    pub background: Option<super::mix::Computed>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Srgb([f32; 4]);

impl Srgb {
    pub fn parse(token: &str) -> Option<Self> {
        let body = token.strip_prefix("color(")?.strip_suffix(')')?;
        let (rgb, alpha) = body.split_once('/').unwrap_or((body, "1"));
        let mut parts = rgb.split_ascii_whitespace();
        if parts.next()? != "srgb" {
            return None;
        }
        let channel = |s: &str| {
            let number = if let Some(p) = s.strip_suffix('%') {
                p.parse::<f32>().ok()? / 100.0
            } else {
                s.parse::<f32>().ok()?
            };
            number.is_finite().then_some(number)
        };
        let channels = [
            channel(parts.next()?)?,
            channel(parts.next()?)?,
            channel(parts.next()?)?,
            channel(alpha.trim())?.clamp(0.0, 1.0),
        ];
        parts.next().is_none().then_some(Self(channels))
    }

    #[cfg(feature = "paint")]
    pub fn css(self) -> String {
        let [r, g, b, a] = self.0;
        let alpha = if a == 1.0 {
            String::new()
        } else {
            format!(" / {a}")
        };
        format!("color(srgb {r} {g} {b}{alpha})")
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Gradient {
    function: String,
    geometry: String,
    method: String,
    stops: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Failure {
    Invalid,
    Unknown,
}
use Failure::{Invalid, Unknown};

fn polar(word: &str) -> bool {
    matches!(word, "hsl" | "hwb" | "lch" | "oklch")
}

fn space(word: &str) -> bool {
    polar(word)
        || matches!(
            word,
            "lab"
                | "oklab"
                | "srgb"
                | "srgb-linear"
                | "xyz"
                | "xyz-d50"
                | "xyz-d65"
                | "display-p3"
                | "display-p3-linear"
                | "a98-rgb"
                | "prophoto-rgb"
                | "rec2020"
        )
}

fn interpolation(tokens: &mut Vec<&str>) -> Result<String, Failure> {
    let Some(i) = tokens.iter().position(|word| *word == "in") else {
        return Ok(String::new());
    };
    let name = *tokens.get(i + 1).ok_or(Invalid)?;
    if name.starts_with("--") {
        return Err(Unknown);
    }
    if !space(name) {
        return Err(Invalid);
    }
    let mut method = if name == "xyz" { "xyz-d65" } else { name }.to_string();
    let mut end = i + 2;
    if let Some(hue @ ("shorter" | "longer" | "increasing" | "decreasing")) =
        tokens.get(end).copied()
    {
        if !polar(name) || tokens.get(end + 1) != Some(&"hue") {
            return Err(Invalid);
        }
        if hue != "shorter" {
            method.push_str(&format!(" {hue} hue"));
        }
        end += 2;
    }
    if i != 0 && end != tokens.len() {
        return Err(Invalid);
    }
    tokens.drain(i..end);
    Ok(method)
}

fn length(s: &str) -> bool {
    s == "0"
        || ["em", "px", "%"].into_iter().any(|suffix| {
            s.strip_suffix(suffix)
                .and_then(|v| v.parse::<f32>().ok())
                .is_some_and(f32::is_finite)
        })
}

fn position(tokens: &[&str]) -> Result<String, Failure> {
    let axis = |s: &str| match s {
        "top" | "left" => Some("0%".to_string()),
        "right" | "bottom" => Some("100%".to_string()),
        "center" => Some("50%".to_string()),
        "0" => Some("0px".to_string()),
        n if length(n) => Some(n.to_string()),
        _ => None,
    };
    let (x, y) = match tokens {
        [v @ ("top" | "bottom")] => ("center", *v),
        [x] => (*x, "center"),
        ["top" | "bottom", n] if length(n) => return Err(Invalid),
        [v @ ("top" | "bottom"), x @ ("left" | "right" | "center")] => (*x, *v),
        ["center", x @ ("left" | "right")] => (*x, "center"),
        [x, y] if !matches!(*x, "top" | "bottom") && !matches!(*y, "left" | "right") => (*x, *y),
        [_, _, _] if tokens.iter().all(|v| axis(v).is_some()) => return Err(Invalid),
        ["left", x, "top", y] | ["top", y, "left", x] if length(x) && length(y) => (*x, *y),
        _ => return Err(Unknown),
    };
    Ok(format!(
        "at {} {}",
        axis(x).ok_or(Unknown)?,
        axis(y).ok_or(Unknown)?
    ))
}

fn geometry(kind: &str, tokens: &[&str]) -> Result<String, Failure> {
    if tokens.iter().any(|t| {
        space(t)
            || matches!(
                *t,
                "in" | "hue" | "shorter" | "longer" | "increasing" | "decreasing"
            )
    }) {
        return Err(Invalid);
    }
    if tokens.is_empty() {
        return Ok(String::new());
    }
    if kind == "linear-gradient" {
        return match tokens {
            [angle] if parse_css_angle(angle).is_some() => Ok(angle.to_string()),
            ["to", "top" | "bottom" | "left" | "right"]
            | ["to", "left" | "right", "top" | "bottom"] => Ok(tokens.join(" ")),
            ["to", v @ ("top" | "bottom"), h @ ("left" | "right")] => Ok(format!("to {h} {v}")),
            _ => Err(Unknown),
        };
    }
    let (shape, at) = match tokens.iter().position(|t| *t == "at") {
        Some(i) => (&tokens[..i], position(&tokens[i + 1..])?),
        None => (tokens, String::new()),
    };
    let shape = match (kind, shape) {
        (_, []) => String::new(),
        ("conic-gradient", ["from", angle]) if parse_css_angle(angle).is_some() => shape.join(" "),
        ("radial-gradient", _) if parse_radial_gradient_geometry(&shape.join(" ")).is_some() => {
            match shape {
                ["ellipse", a, b] if length(a) && length(b) => format!("{a} {b}"),
                ["circle", a] if length(a) => a.to_string(),
                _ => shape.join(" "),
            }
        }
        _ => return Err(Unknown),
    };
    Ok(format!("{shape} {at}").trim().to_string())
}

impl Gradient {
    pub(super) fn parse(value: &str) -> Result<Self, Failure> {
        let (name, body) = value.trim().split_once('(').ok_or(Unknown)?;
        let function = name.to_ascii_lowercase();
        let kind = function.strip_prefix("repeating-").unwrap_or(&function);
        if !matches!(
            kind,
            "linear-gradient" | "radial-gradient" | "conic-gradient"
        ) || !body.is_ascii()
            || body.contains("/*")
            || body.contains('\\')
            || find_matching_paren(body) != Some(body.len().saturating_sub(1))
        {
            return Err(Unknown);
        }
        let body = body.strip_suffix(')').ok_or(Unknown)?.to_ascii_lowercase();
        if ["var(", "env(", "attr(", "calc(", "if("]
            .into_iter()
            .any(|f| body.contains(f))
        {
            return Err(Unknown);
        }
        let mut parts = split_top_level(&body, ',');
        if parts.iter().any(|p| p.trim().is_empty()) {
            return Err(Invalid);
        }
        let mut first = split_ws_paren(parts[0]);
        let mut method = interpolation(&mut first)?;
        let has_prelude = !method.is_empty()
            || first.first().is_some_and(|t| {
                space(t)
                    || matches!(
                        *t,
                        "at" | "to"
                            | "from"
                            | "circle"
                            | "ellipse"
                            | "shorter"
                            | "longer"
                            | "increasing"
                            | "decreasing"
                            | "specified"
                    )
                    || length(t)
                    || parse_css_angle(t).is_some()
                    || t.ends_with("-side")
                    || t.ends_with("-corner")
            });
        let geometry = if has_prelude {
            parts.remove(0);
            geometry(kind, &first)?
        } else {
            String::new()
        };
        let mut modern = false;
        let mut stops = Vec::with_capacity(parts.len());
        for part in parts {
            let tokens = split_ws_paren(part);
            let (&color, positions) = tokens.split_first().ok_or(Invalid)?;
            if space(color) || tokens.contains(&"in") {
                return Err(Invalid);
            }
            if positions.len() > 2
                || !positions.iter().all(|p| {
                    if kind == "conic-gradient" {
                        parse_css_angle(p).is_some() || (p.ends_with('%') && length(p)) || *p == "0"
                    } else {
                        length(p)
                    }
                })
            {
                return Err(Unknown);
            }
            if Srgb::parse(color).is_some() {
                modern = true;
            } else if color.starts_with("rgb(")
                || color.starts_with("rgba(")
                || color.starts_with("hsl(")
                || color.starts_with("hsla(")
                || !color.contains('(')
            {
                parse_color(color).ok_or(Unknown)?;
            } else {
                return Err(Unknown);
            }
            stops.push(tokens.join(" "));
        }
        if stops.len() < 2 {
            return Err(Unknown);
        }
        if method == if modern { "oklab" } else { "srgb" } {
            method.clear();
        }
        Ok(Self {
            function,
            geometry,
            method,
            stops,
        })
    }

    // Raster geometry is parsed by the existing renderer. Keep its original
    // position syntax and omit only the interpolation clause from its input.
    pub(super) fn raster_input(&self, value: &str) -> Option<String> {
        let (_, body) = value.trim().split_once('(')?;
        let (head, stops) = body.split_once(',')?;
        let lower = head.to_ascii_lowercase();
        let mut tokens = split_ws_paren(&lower);
        if interpolation(&mut tokens).ok()?.is_empty() {
            return None;
        }
        let prefix = if tokens.is_empty() {
            String::new()
        } else {
            format!("{}, ", tokens.join(" "))
        };
        Some(format!("{}({prefix}{stops}", self.function))
    }

    #[cfg(feature = "paint")]
    pub fn computed(&self, font: f32) -> Option<String> {
        let resolve = |token: &str| {
            token
                .strip_suffix("em")
                .and_then(|n| n.parse::<f32>().ok())
                .map_or_else(|| token.to_string(), |n| format!("{}px", n * font))
        };
        let mut head = self
            .geometry
            .split_ascii_whitespace()
            .map(resolve)
            .collect::<Vec<_>>();
        if !self.method.is_empty() {
            head.push(format!("in {}", self.method));
        }
        let mut parts = Vec::new();
        if !head.is_empty() {
            parts.push(head.join(" "));
        }
        for stop in &self.stops {
            let tokens = split_ws_paren(stop);
            let mut css = if let Some(srgb) = Srgb::parse(tokens[0]) {
                srgb.css()
            } else {
                crate::paint::css_color(parse_color(tokens[0])?)
            };
            for token in &tokens[1..] {
                css.push(' ');
                css.push_str(&resolve(token));
            }
            parts.push(css);
        }
        Some(format!("{}({})", self.function, parts.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{compute_style, invalid_gradient, supports_declaration};

    #[test]
    fn invalid_interpolation_does_not_erase_the_cascade_winner() {
        for value in [
            "linear-gradient(in, green, blue)",
            "radial-gradient(ellipse in hsl shorter, green, blue)",
            "conic-gradient(in xyz longer hue, green, blue)",
            "linear-gradient(in lch in lab, green, blue)",
            "linear-gradient(green, blue, oklch)",
            "linear-gradient(, green, blue)",
            "radial-gradient(at top 5px, green, blue)",
        ] {
            assert!(invalid_gradient(value), "{value}");
            assert!(!supports_declaration("background-image", value), "{value}");
            let style = compute_style(
                "div",
                Some(&format!(
                    "background-image:linear-gradient(black,white);background-image:{value}"
                )),
            );
            assert_eq!(style.background_gradient().unwrap().1[0].0, [0, 0, 0, 255]);
        }
        for value in [
            "linear-gradient(in var(--space), green, blue)",
            "radial-gradient(in --profile, green, blue)",
            "linear-gradient(red, 40%, black), url('test.png')",
            "conic-gradient(at center, green, calc(10% + 60deg), blue)",
        ] {
            assert!(!invalid_gradient(value), "{value}");
        }
    }

    #[test]
    fn unhandled_layers_and_variable_stops_still_use_the_existing_parser() {
        let style = compute_style("div", Some("background-image:linear-gradient(var(--tint, red), navy), radial-gradient(lime, black)"));
        assert_eq!(style.background_gradient_layers().len(), 2);
        assert_eq!(style.background_gradient().unwrap().1[0].0, [255, 0, 0, 255]);
        assert!(supports_declaration(
            "background-image",
            "linear-gradient(in var(--space), red, navy)"
        ));
    }

    #[cfg(feature = "paint")]
    #[test]
    fn shorthand_reset_clears_retained_syntax_without_altering_color() {
        let style = compute_style("div", Some("color:color(srgb 0.5 0 1); background-image:linear-gradient(in hsl, red, blue); background:black"));
        let css = crate::paint::non_geometric_computed_style(&style);
        assert_eq!(css["color"], "color(srgb 0.5 0 1)");
        assert!(style.color_syntax().unwrap().gradient.is_none());
        assert!(style.background_gradient_layers().is_empty());
    }

    #[cfg(feature = "paint")]
    #[test]
    fn computed_interpolation_keeps_geometry_and_resolves_relative_lengths() {
        let image = |value: &str| {
            assert!(supports_declaration("background-image", value), "{value}");
            let mut style = compute_style("div", Some(&format!("background-image:{value}")));
            style.font_size = Some(12.0);
            assert_eq!(style.background_gradient_layers().len(), 1, "{value}");
            crate::paint::non_geometric_computed_style(&style)["background-image"].clone()
        };
        let colors = "rgb(0, 255, 0), rgb(0, 0, 128)";
        assert_eq!(
            image("linear-gradient(in xyz to bottom right, lime, navy)"),
            format!("linear-gradient(to right bottom in xyz-d65, {colors})")
        );
        assert_eq!(
            image("radial-gradient(ellipse 25% 2em at right center in srgb, lime, navy)"),
            format!("radial-gradient(25% 24px at 100% 50%, {colors})")
        );
        assert_eq!(
            image("conic-gradient(in lch shorter hue from 15deg at left 2px top 3em, lime, navy)"),
            format!("conic-gradient(from 15deg at 2px 36px in lch, {colors})")
        );
        assert_eq!(
            image("linear-gradient(in oklab, color(srgb 25% 0 1), #123)"),
            "linear-gradient(color(srgb 0.25 0 1), rgb(17, 34, 51))"
        );
        assert_eq!(
            image("linear-gradient(in srgb, color(srgb 0 0 1), #123)"),
            "linear-gradient(in srgb, color(srgb 0 0 1), rgb(17, 34, 51))"
        );
    }
}
