//! Parse transforms that can be resolved without a document or reference box.

use cssparser::{match_ignore_ascii_case, ParseError, Parser, ParserInput, Token};
use deno_core::op2;
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct TransformList {
    is_2d: bool,
    operations: Vec<Transform>,
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "values", rename_all = "snake_case")]
enum Transform {
    Matrix2d([f64; 6]),
    Matrix3d([f64; 16]),
    Translate([f64; 3]),
    Scale([f64; 3]),
    Rotate([f64; 4]),
    Skew([f64; 2]),
    Perspective(f64),
}

#[op2]
#[serde]
pub(crate) fn op_parse_dom_matrix(#[string] source: &str) -> Option<TransformList> {
    parse_transform_list(source).ok()
}

type ParseResult<'i, T> = Result<T, ParseError<'i, ()>>;

fn parse_transform_list(source: &str) -> ParseResult<'_, TransformList> {
    let mut list = TransformList {
        is_2d: true,
        operations: Vec::new(),
    };
    let mut input = ParserInput::new(source);
    let mut parser = Parser::new(&mut input);
    if source.is_empty()
        || parser
            .try_parse(|p| p.expect_ident_matching("none"))
            .is_ok()
    {
        parser.expect_exhausted()?;
        return Ok(list);
    }
    loop {
        let name = parser.expect_function()?.clone();
        let transform = parser.parse_nested_block(|p| parse_transform(&name, p))?;
        list.is_2d &= match_ignore_ascii_case! { &name,
            "matrix3d" | "translate3d" | "translatez" | "scale3d" | "scalez" |
            "rotate3d" | "rotatex" | "rotatey" | "rotatez" | "perspective" => false,
            _ => true,
        };
        list.operations.push(transform);
        if parser.is_exhausted() {
            return Ok(list);
        }
    }
}

fn parse_transform<'i>(name: &str, p: &mut Parser<'i, '_>) -> ParseResult<'i, Transform> {
    use Argument::{Angle, Length, Number, Scale};
    Ok(match_ignore_ascii_case! { name,
        "matrix" => Transform::Matrix2d(arguments(p, [Number; 6])?),
        "matrix3d" => Transform::Matrix3d(arguments(p, [Number; 16])?),
        "translate" => {
            let x = argument(p, Length)?;
            let y = optional_argument(p, Length, 0.0)?;
            Transform::Translate([x, y, 0.0])
        },
        "translatex" => Transform::Translate([argument(p, Length)?, 0.0, 0.0]),
        "translatey" => Transform::Translate([0.0, argument(p, Length)?, 0.0]),
        "translatez" => Transform::Translate([0.0, 0.0, argument(p, Length)?]),
        "translate3d" => Transform::Translate(arguments(p, [Length; 3])?),
        "scale" => {
            let x = argument(p, Scale)?;
            let y = optional_argument(p, Scale, x)?;
            Transform::Scale([x, y, 1.0])
        },
        "scalex" => Transform::Scale([argument(p, Scale)?, 1.0, 1.0]),
        "scaley" => Transform::Scale([1.0, argument(p, Scale)?, 1.0]),
        "scalez" => Transform::Scale([1.0, 1.0, argument(p, Scale)?]),
        "scale3d" => Transform::Scale(arguments(p, [Scale; 3])?),
        "rotate" | "rotatez" => Transform::Rotate([0.0, 0.0, 1.0, argument(p, Angle)?]),
        "rotatex" => Transform::Rotate([1.0, 0.0, 0.0, argument(p, Angle)?]),
        "rotatey" => Transform::Rotate([0.0, 1.0, 0.0, argument(p, Angle)?]),
        "rotate3d" => Transform::Rotate(arguments(p, [Number, Number, Number, Angle])?),
        "skew" => {
            let x = argument(p, Angle)?;
            Transform::Skew([x, optional_argument(p, Angle, 0.0)?])
        },
        "skewx" => Transform::Skew([argument(p, Angle)?, 0.0]),
        "skewy" => Transform::Skew([0.0, argument(p, Angle)?]),
        "perspective" => {
            if p.try_parse(|p| p.expect_ident_matching("none")).is_ok() {
                Transform::Perspective(0.0)
            } else {
                let state = p.state();
                let calculated = matches!(p.next()?, Token::Function(_));
                p.reset(&state);
                let depth = argument(p, Length)?;
                // A literal negative length fails parsing. CSS math is
                // accepted and clamped to the function's nonnegative range.
                if depth < 0.0 && !calculated {
                    return Err(p.new_custom_error(()));
                }
                Transform::Perspective(-1.0 / depth.max(1.0))
            }
        },
        _ => return Err(p.new_custom_error(())),
    })
}

#[derive(Clone, Copy)]
enum Argument {
    Number,
    Length,
    Angle,
    Scale,
}

fn arguments<'i, const N: usize>(
    p: &mut Parser<'i, '_>,
    arguments: [Argument; N],
) -> ParseResult<'i, [f64; N]> {
    let mut values = [0.0; N];
    for (i, kind) in arguments.into_iter().enumerate() {
        if i != 0 {
            p.expect_comma()?;
        }
        values[i] = argument(p, kind)?;
    }
    Ok(values)
}

fn optional_argument<'i>(
    p: &mut Parser<'i, '_>,
    kind: Argument,
    default: f64,
) -> ParseResult<'i, f64> {
    if p.is_exhausted() {
        return Ok(default);
    }
    p.expect_comma()?;
    argument(p, kind)
}

fn argument<'i>(p: &mut Parser<'i, '_>, kind: Argument) -> ParseResult<'i, f64> {
    if matches!(kind, Argument::Length | Argument::Angle) {
        // Unitless literal zero is allowed here. A math function still has
        // to resolve to the requested type, even if its value is zero.
        let zero = p.try_parse(|p| {
            p.skip_whitespace();
            let start = p.position();
            if matches!(p.next()?, Token::Number { .. }) {
                let source = p.slice_from(start);
                let significand = source.split(['e', 'E']).next().unwrap_or(source);
                if !significand.bytes().any(|byte| matches!(byte, b'1'..=b'9')) {
                    return Ok(0.0);
                }
            }
            Err(p.new_custom_error::<_, ()>(()))
        });
        if let Ok(zero) = zero {
            return Ok(zero);
        }
    }
    let Quantity { value, unit } = term(p, 0, matches!(kind, Argument::Scale))?;
    let valid = matches!(
        (kind, unit),
        (Argument::Number | Argument::Scale, Unit::Number)
            | (Argument::Length, Unit::Length)
            | (Argument::Angle, Unit::Angle)
            | (Argument::Scale, Unit::Percentage)
    );
    if !valid || !value.is_finite() {
        return Err(p.new_custom_error(()));
    }
    Ok(value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Number,
    Length,
    Angle,
    Percentage,
}

#[derive(Clone, Copy)]
struct Quantity {
    value: f64,
    unit: Unit,
}

impl Quantity {
    fn number(value: f64) -> Self {
        Self {
            value,
            unit: Unit::Number,
        }
    }

    fn from_dimension(value: f64, unit: &str) -> Option<Self> {
        let (factor, unit) = match_ignore_ascii_case! { unit,
            "px" => (1.0, Unit::Length),
            "cm" => (96.0 / 2.54, Unit::Length),
            "mm" => (96.0 / 25.4, Unit::Length),
            "q" => (96.0 / 101.6, Unit::Length),
            "in" => (96.0, Unit::Length),
            "pt" => (96.0 / 72.0, Unit::Length),
            "pc" => (16.0, Unit::Length),
            "deg" => (1.0, Unit::Angle),
            "grad" => (0.9, Unit::Angle),
            "rad" => (180.0 / std::f64::consts::PI, Unit::Angle),
            "turn" => (360.0, Unit::Angle),
            _ => return None,
        };
        Some(Self {
            value: value * factor,
            unit,
        })
    }
}

// cssparser handles token boundaries, comments and escapes. Math is resolved
// here only for absolute lengths, angles and numbers used by transform lists.
const MAX_MATH_DEPTH: usize = 32;

/// cssparser provides the correct token boundary but stores its value as f32.
/// Read the numeric part of the original token to retain matrix precision.
fn token_number(source: &str) -> Option<f64> {
    let bytes = source.as_bytes();
    let digits = |mut i: usize| {
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let after_sign = |i| i + usize::from(matches!(bytes.get(i), Some(b'+' | b'-')));
    let mut end = digits(after_sign(0));
    if bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
        end = digits(end + 1);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let exponent = after_sign(end + 1);
        let exponent_end = digits(exponent);
        if exponent_end > exponent {
            end = exponent_end;
        }
    }
    source.get(..end)?.parse().ok()
}

fn term<'i>(p: &mut Parser<'i, '_>, depth: usize, scale: bool) -> ParseResult<'i, Quantity> {
    if depth >= MAX_MATH_DEPTH {
        return Err(p.new_custom_error(()));
    }
    p.skip_whitespace();
    let start = p.position();
    let token = p.next()?.clone();
    let number = || token_number(p.slice_from(start)).ok_or_else(|| p.new_custom_error(()));
    let result = match token {
        Token::Number { .. } => Quantity::number(number()?),
        Token::Dimension { unit, .. } => {
            Quantity::from_dimension(number()?, &unit).ok_or_else(|| p.new_custom_error(()))?
        }
        Token::Percentage { .. } if scale => Quantity {
            value: number()? / 100.0,
            unit: Unit::Percentage,
        },
        Token::ParenthesisBlock if depth > 0 => {
            p.parse_nested_block(|p| sum(p, depth + 1, scale))?
        }
        Token::Function(name) => {
            p.parse_nested_block(|p| math_function(&name, p, depth + 1, scale))?
        }
        _ => return Err(p.new_unexpected_token_error(token)),
    };
    result
        .value
        .is_finite()
        .then_some(result)
        .ok_or_else(|| p.new_custom_error(()))
}

fn math_function<'i>(
    name: &str,
    p: &mut Parser<'i, '_>,
    depth: usize,
    scale: bool,
) -> ParseResult<'i, Quantity> {
    let mut value = sum(p, depth, scale)?;
    Ok(match_ignore_ascii_case! { name,
        "calc" => value,
        "min" | "max" => {
            let min = name.eq_ignore_ascii_case("min");
            while !p.is_exhausted() {
                p.expect_comma()?;
                let next = sum(p, depth, scale)?;
                if next.unit != value.unit {
                    return Err(p.new_custom_error(()));
                }
                value.value = if min { value.value.min(next.value) } else { value.value.max(next.value) };
            }
            value
        },
        "clamp" => {
            p.expect_comma()?;
            let center = sum(p, depth, scale)?;
            p.expect_comma()?;
            let upper = sum(p, depth, scale)?;
            if value.unit != center.unit || value.unit != upper.unit {
                return Err(p.new_custom_error(()));
            }
            value.value = center.value.min(upper.value).max(value.value);
            value
        },
        "abs" => Quantity { value: value.value.abs(), ..value },
        "sign" => Quantity::number(if value.value == 0.0 { value.value } else { value.value.signum() }),
        _ => return Err(p.new_custom_error(())),
    })
}

fn sum<'i>(p: &mut Parser<'i, '_>, depth: usize, scale: bool) -> ParseResult<'i, Quantity> {
    let mut value = product(p, depth, scale)?;
    while let Ok(operator) = p.try_parse(sum_operator) {
        let next = product(p, depth, scale)?;
        if next.unit != value.unit {
            return Err(p.new_custom_error(()));
        }
        if operator == '+' {
            value.value += next.value;
        } else {
            value.value -= next.value;
        }
    }
    Ok(value)
}

fn sum_operator<'i>(p: &mut Parser<'i, '_>) -> ParseResult<'i, char> {
    // Whitespace is required on both sides of binary + and - in CSS math.
    if !matches!(p.next_including_whitespace()?, Token::WhiteSpace(_)) {
        return Err(p.new_custom_error(()));
    }
    let operator = match p.next()? {
        Token::Delim(operator @ ('+' | '-')) => *operator,
        _ => return Err(p.new_custom_error(())),
    };
    if !matches!(p.next_including_whitespace()?, Token::WhiteSpace(_)) {
        return Err(p.new_custom_error(()));
    }
    Ok(operator)
}

fn product<'i>(p: &mut Parser<'i, '_>, depth: usize, scale: bool) -> ParseResult<'i, Quantity> {
    let mut value = term(p, depth, scale)?;
    while let Ok(operator) = p.try_parse(|p| match p.next()? {
        Token::Delim(operator @ ('*' | '/')) => Ok(*operator),
        _ => Err(p.new_custom_error::<_, ()>(())),
    }) {
        let next = term(p, depth, scale)?;
        value = match operator {
            '*' if next.unit == Unit::Number => Quantity {
                value: value.value * next.value,
                ..value
            },
            '*' if value.unit == Unit::Number => Quantity {
                value: value.value * next.value,
                ..next
            },
            '/' if next.value != 0.0 && next.unit == Unit::Number => Quantity {
                value: value.value / next.value,
                ..value
            },
            '/' if next.value != 0.0 && value.unit == next.unit => {
                Quantity::number(value.value / next.value)
            }
            _ => return Err(p.new_custom_error(())),
        };
    }
    Ok(value)
}
