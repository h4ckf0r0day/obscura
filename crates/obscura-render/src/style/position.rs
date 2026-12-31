//! Resolve the percentage part against the space left after sizing the image.
use super::{resolve_contextual_length, split_top_level, split_ws_paren};
use crate::{BackgroundPosition, BackgroundPositionAxis, LayoutStyle};

#[derive(Clone, Copy, Debug, Default)]
struct Offset {
    percent: Option<f32>,
    px: f32,
}

impl Offset {
    fn percent(value: f32) -> Self {
        Self {
            percent: Some(value),
            px: 0.,
        }
    }

    fn from_end(self) -> Self {
        Self {
            percent: Some(100. - self.percent.unwrap_or(0.)),
            px: -self.px,
        }
    }

    fn axis(self) -> BackgroundPositionAxis {
        BackgroundPositionAxis::length_percentage(self.px, self.percent.unwrap_or(0.) / 100.)
    }

    #[cfg(feature = "paint")]
    fn css(self) -> String {
        match self.percent {
            Some(p) if self.px != 0. => {
                let op = if self.px < 0. { '-' } else { '+' };
                format!("calc({p}% {op} {}px)", self.px.abs())
            }
            Some(p) => format!("{p}%"),
            None => format!("{}px", self.px),
        }
    }
}

#[derive(Clone, Copy)]
struct Units {
    em: f32,
    rem: f32,
    vw: f32,
    vh: f32,
}
const DEFAULT: Units = Units {
    em: 16.,
    rem: 16.,
    vw: 1.,
    vh: 1.,
};

impl Units {
    fn numeric(self, text: &str) -> Option<Offset> {
        let calc = text.strip_prefix("calc(").and_then(|s| s.strip_suffix(')'));
        let mut tokens = calc.unwrap_or(text).split_ascii_whitespace();
        let mut result = Offset::default();
        let mut sign = 1.;
        loop {
            let token = tokens.next()?;
            if let Some(value) = token.strip_suffix('%') {
                *result.percent.get_or_insert(0.) += sign * value.parse::<f32>().ok()?;
            } else {
                if !["px", "pt", "rem", "em", "ex", "vw", "vh", "vmin", "vmax"]
                    .iter()
                    .any(|u| token.ends_with(u))
                    && (calc.is_some() || token.parse::<f32>().ok()? != 0.)
                {
                    return None;
                }
                result.px += sign
                    * resolve_contextual_length(token, self.em, self.rem, self.vw, self.vh, 0.)?;
            }
            sign = match tokens.next() {
                None => break,
                Some("+") if calc.is_some() => 1.,
                Some("-") if calc.is_some() => -1.,
                _ => return None,
            };
        }
        result.axis().resolve(100.).is_finite().then_some(result)
    }

    fn layer(self, layer: &str) -> Option<[Offset; 2]> {
        let fields = split_ws_paren(layer);
        let center = Offset::percent(50.);
        let horizontal = |s: &str| match s {
            "left" => Some(Offset::percent(0.)),
            "right" => Some(Offset::percent(100.)),
            "center" => Some(center),
            _ => self.numeric(s),
        };
        let vertical = |s: &str| match s {
            "top" => Some(Offset::percent(0.)),
            "bottom" => Some(Offset::percent(100.)),
            "center" => Some(center),
            _ => self.numeric(s),
        };
        match fields.as_slice() {
            [v @ ("top" | "bottom")] => Some([center, vertical(v)?]),
            [x] => Some([horizontal(x)?, center]),
            [y @ ("top" | "bottom" | "center"), x @ ("left" | "right" | "center")] => {
                Some([horizontal(x)?, vertical(y)?])
            }
            [x, y] => Some([horizontal(x)?, vertical(y)?]),
            [_, _, _] | [_, _, _, _] => {
                let mut tokens = fields.iter().copied().peekable();
                let mut axes = [None; 2];
                let mut centered = false;
                for _ in 0..2 {
                    let edge = tokens.next()?;
                    let index = match edge {
                        "center" if !centered => {
                            centered = true;
                            continue;
                        }
                        "left" | "right" => 0,
                        "top" | "bottom" => 1,
                        _ => return None,
                    };
                    if axes[index].is_some() {
                        return None;
                    }
                    let offset = if let Some(number) = tokens.peek().and_then(|s| self.numeric(s)) {
                        tokens.next();
                        number
                    } else {
                        Offset::percent(0.)
                    };
                    axes[index] = Some(if matches!(edge, "bottom" | "right") {
                        offset.from_end()
                    } else {
                        offset
                    });
                }
                tokens
                    .next()
                    .is_none()
                    .then(|| axes.map(|v| v.unwrap_or(center)))
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Layers {
    values: Vec<[Offset; 2]>,
    #[cfg(feature = "paint")]
    deferred: Option<Box<str>>,
}
impl Layers {
    fn parse(value: &str, units: Units) -> Option<Self> {
        let lower = value.trim().to_ascii_lowercase();
        let values = split_top_level(&lower, ',')
            .into_iter()
            .map(|s| units.layer(s))
            .collect::<Option<Vec<_>>>()?;
        #[cfg(feature = "paint")]
        let deferred = ["em", "ex", "vw", "vh", "vmin", "vmax"]
            .iter()
            .any(|unit| lower.contains(unit))
            .then(|| lower.into_boxed_str());
        Some(Self {
            values,
            #[cfg(feature = "paint")]
            deferred,
        })
    }

    fn first(&self) -> BackgroundPosition {
        let [x, y] = self.values[0];
        BackgroundPosition::new(x.axis(), y.axis())
    }

    #[cfg(feature = "paint")]
    pub(crate) fn css(&self) -> String {
        self.values
            .iter()
            .map(|[x, y]| format!("{} {}", x.css(), y.css()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub(super) fn first(value: &str) -> Option<BackgroundPosition> {
    Some(Layers::parse(value, DEFAULT)?.first())
}

pub(super) fn apply(style: &mut LayoutStyle, value: &str) {
    let Some(layers) = Layers::parse(
        value,
        Units {
            em: style.font_size.unwrap_or(16.),
            ..DEFAULT
        },
    ) else {
        return;
    };
    style.background_layers_mut().background_position = layers.first();
    #[cfg(feature = "paint")]
    {
        style
            .extras_mut()
            .color_syntax
            .get_or_insert_with(Default::default)
            .positions = Some(layers);
    }
}

#[cfg(feature = "paint")]
pub(crate) fn resolve(style: &mut LayoutStyle, em: f32, rem: f32, vw: f32, vh: f32) {
    let Some(layers) = style
        .extras
        .as_deref_mut()
        .and_then(|e| e.color_syntax.as_deref_mut())
        .and_then(|s| s.positions.as_mut())
    else {
        return;
    };
    if let Some(value) = layers.deferred.as_deref() {
        if let Some(result) = Layers::parse(value, Units { em, rem, vw, vh }) {
            let first = result.first();
            *layers = result;
            style.background_layers_mut().background_position = first;
        }
    }
}

#[cfg(all(test, feature = "paint"))]
mod tests {
    use super::*;
    use crate::paint::non_geometric_computed_style;
    use crate::style::{compute_style, supports_declaration};

    #[test]
    fn position_preserves_edge_offsets_and_all_layers() {
        let s = compute_style(
            "div",
            Some("background-position:right -18px top 17px, center right 7%, bottom 16% left"),
        );
        assert_eq!(
            non_geometric_computed_style(&s)["background-position"],
            "calc(100% + 18px) 17px, 93% 50%, 0% 84%"
        );
        assert_eq!(s.background_position().x.resolve(200.), 218.);
        assert_eq!(s.background_position().y.resolve(80.), 17.);
    }
    #[test]
    fn position_resolves_against_the_final_font_size() {
        let mut s = compute_style(
            "div",
            Some("background-position:calc(10px + 0.5em) calc(10px - 0.5em);font-size:40px"),
        );
        resolve(&mut s, 40., 16., 8., 6.);
        assert_eq!(
            non_geometric_computed_style(&s)["background-position"],
            "30px -10px"
        );
        assert_eq!(s.background_position().x.resolve(100.), 30.);
        assert_eq!(s.background_position().y.resolve(0.), -10.);
    }
    #[test]
    fn position_rejects_invalid_axes_and_missing_layers() {
        for bad in [
            "left right",
            "top 2px",
            "left top 2px bottom",
            "top 5% bottom",
            "left,",
            "left 2",
            "3px 2px 1px",
        ] {
            assert!(!supports_declaration("background-position", bad), "{bad}");
        }
        let s = compute_style(
            "div",
            Some("background-position:top right;background-position:left right"),
        );
        assert_eq!(
            non_geometric_computed_style(&s)["background-position"],
            "100% 0%"
        );
        let reset = compute_style("div", Some("background-position:center;background:none"));
        assert_eq!(
            non_geometric_computed_style(&reset)["background-position"],
            "0% 0%"
        );
    }
}

#[cfg(feature = "paint")]
impl BackgroundPosition {
    pub(crate) fn css(self) -> String {
        let axis = |v: BackgroundPositionAxis| {
            Offset {
                percent: (v.percentage != 0. || v.length == 0.).then_some(v.percentage * 100.),
                px: v.length,
            }
            .css()
        };
        format!("{} {}", axis(self.x), axis(self.y))
    }
}
