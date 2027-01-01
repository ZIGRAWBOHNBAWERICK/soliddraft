//! Makes OpenCASCADE's trimmed-face IGES files readable by Catallax's strict IGES reader:
//! type-108 planes become type-190 plane surfaces, a type-120 full revolution of a circle
//! becomes a type-196 spherical surface, and decimal noise below 1e-9 file units is removed so
//! the written trim boundaries meet exactly as the reader requires. Existing directory entries
//! keep their sequence numbers; added point, direction and surface entries come after them.

use std::collections::BTreeMap;
use std::f64::consts::TAU;

/// Rewritten bytes when `source` is an ASCII IGES file using a type-108 plane or a type-120
/// spherical revolution; `None` when it needs none of this or cannot be read as one.
pub(super) fn planes_as_surfaces(source: &[u8]) -> Option<Vec<u8>> {
    if !source.is_ascii() {
        return None;
    }
    let text = std::str::from_utf8(source).ok()?;
    let mut sections: BTreeMap<u8, Vec<&str>> = BTreeMap::new();
    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() {
            continue;
        }
        let section = *line.as_bytes().get(72)?;
        if !matches!(section, b'S' | b'G' | b'D' | b'P' | b'T') {
            return None;
        }
        sections.entry(section).or_default().push(line);
    }
    let directory = sections.get(&b'D')?;
    let parameters = sections.get(&b'P')?;
    if directory.is_empty() || !directory.len().is_multiple_of(2) {
        return None;
    }
    let mut entities = Vec::with_capacity(directory.len() / 2);
    for pair in directory.as_chunks::<2>().0 {
        entities.push(parse_entity(pair, parameters)?);
    }
    let mut has_plane = false;
    let mut spheres = Vec::new();
    for (index, entity) in entities.iter().enumerate() {
        if entity.kind == 108 {
            has_plane = true;
        }
        if entity.kind == 120
            && let Some(converted) = spherical(entity, &entities)
        {
            spheres.push((index, converted));
        }
    }
    if !has_plane && spheres.is_empty() {
        return None;
    }

    let original = entities.len();
    let mut out = entities;
    let mut added: Vec<Entity> = Vec::new();
    for (index, entity) in out.iter_mut().enumerate() {
        if entity.kind == 108 {
            let a = number(entity.params.first()?)?;
            let b = number(entity.params.get(1)?)?;
            let c = number(entity.params.get(2)?)?;
            let d = number(entity.params.get(3)?)?;
            let squared = a * a + b * b + c * c;
            if !(squared.is_finite() && squared > 0.0) {
                return None;
            }
            let point = [a * d / squared, b * d / squared, c * d / squared];
            if !point.iter().all(|value| value.is_finite()) {
                return None;
            }
            let point_seq = 2 * (original + added.len()) + 1;
            added.push(point_entity(
                116,
                point_seq,
                vec![text_number(point[0]), text_number(point[1]), text_number(point[2])],
            ));
            let direction_seq = 2 * (original + added.len()) + 1;
            added.push(point_entity(123, direction_seq, vec![text_number(a), text_number(b), text_number(c)]));
            let transform = entity.transform;
            let level = entity.level;
            let colour = entity.colour;
            entity.kind = 190;
            entity.form = 0;
            entity.params = vec![point_seq.to_string(), direction_seq.to_string(), "0".into()];
            entity.transform = transform;
            entity.level = level;
            entity.colour = colour;
        } else if let Some((_, sphere)) = spheres.iter().find(|(at, _)| *at == index) {
            let point_seq = 2 * (original + added.len()) + 1;
            added.push(point_entity(
                116,
                point_seq,
                vec![text_number(sphere.center[0]), text_number(sphere.center[1]), text_number(sphere.center[2])],
            ));
            let direction_seq = 2 * (original + added.len()) + 1;
            added.push(point_entity(
                123,
                direction_seq,
                vec![text_number(sphere.axis[0]), text_number(sphere.axis[1]), text_number(sphere.axis[2])],
            ));
            entity.kind = 196;
            entity.form = 0;
            entity.params =
                vec![point_seq.to_string(), text_number(sphere.radius), direction_seq.to_string(), "0".into()];
            entity.transform = 0;
        }
    }
    out.extend(added);

    for entity in &mut out {
        for param in &mut entity.params {
            *param = if entity.kind == 124 { snap_turn(param) } else { round_token(param) };
        }
    }

    let mut out_lines: Vec<u8> = Vec::with_capacity(source.len() + out.len() * 80);
    let mut sequence = 1usize;
    let mut push = |line: &str, section: u8| {
        let body = line.get(..line.len().min(72)).unwrap_or(line);
        let mut fixed = vec![b' '; 80];
        let n = body.len().min(72);
        fixed[..n].copy_from_slice(&body.as_bytes()[..n]);
        fixed[72] = section;
        let number = sequence.to_string();
        let at = 80usize.saturating_sub(number.len());
        fixed[at..at + number.len()].copy_from_slice(number.as_bytes());
        out_lines.extend_from_slice(&fixed);
        out_lines.extend_from_slice(b"\r\n");
        sequence += 1;
    };
    for line in sections.get(&b'S').into_iter().flatten() {
        push(line, b'S');
    }
    for line in sections.get(&b'G').into_iter().flatten() {
        push(line, b'G');
    }
    let mut p_lines: Vec<(String, usize)> = Vec::new();
    let mut d_lines: Vec<(String, String)> = Vec::new();
    for (index, entity) in out.iter().enumerate() {
        let mut data = entity.kind.to_string();
        for param in &entity.params {
            data.push(',');
            data.push_str(param);
        }
        data.push(';');
        let bytes = data.as_bytes();
        let start = p_lines.len() + 1;
        let mut at = 0;
        while at < bytes.len() {
            let end = (at + 64).min(bytes.len());
            let mut line = vec![b' '; 64];
            line[..end - at].copy_from_slice(&bytes[at..end]);
            p_lines.push((String::from_utf8(line).expect("ascii"), 2 * index + 1));
            at = end;
        }
        let count = p_lines.len() + 1 - start;
        d_lines.push(d_pair(entity, start, count));
    }
    for pair in d_lines {
        push(&pair.0, b'D');
        push(&pair.1, b'D');
    }
    for (data, pointer) in p_lines {
        let mut fixed = vec![b' '; 72];
        let n = data.len().min(64);
        fixed[..n].copy_from_slice(&data.as_bytes()[..n]);
        let pointer = format!("{pointer:>8}");
        fixed[64..72].copy_from_slice(pointer.as_bytes());
        push(std::str::from_utf8(&fixed).expect("ascii"), b'P');
    }
    for line in sections.get(&b'T').into_iter().flatten() {
        push(line, b'T');
    }
    Some(out_lines)
}

struct Entity {
    kind: u32,
    form: u32,
    transform: usize,
    level: i64,
    colour: i64,
    status: i64,
    params: Vec<String>,
}

struct Sphere {
    center: [f64; 3],
    axis: [f64; 3],
    radius: f64,
}

fn dir_field(line: &str, i: usize) -> &str {
    line.get(i * 8..i * 8 + 8).map(str::trim).unwrap_or("")
}

fn parse_entity(pair: &[&str], parameters: &[&str]) -> Option<Entity> {
    let field = dir_field;
    let int = |text: &str| -> Option<usize> { if text.is_empty() { Some(0) } else { text.parse().ok() } };
    let signed = |text: &str| -> i64 { text.parse().unwrap_or(0) };
    let kind = u32::try_from(int(field(pair[0], 0))?).ok()?;
    let start = int(field(pair[0], 1))?;
    let transform = int(field(pair[0], 6))?;
    let count = int(field(pair[1], 3))?;
    let form = int(field(pair[1], 4))? as u32;
    let level = signed(field(pair[0], 4));
    let colour = signed(field(pair[1], 2));
    let status = signed(field(pair[0], 8));
    let start = start.checked_sub(1)?;
    let lines = parameters.get(start..start.checked_add(count)?)?;
    let data: String = lines.iter().map(|line| &line[..line.len().min(64)]).collect();
    let data = data.split(';').next()?;
    let mut tokens = data.split(',').map(str::trim);
    if tokens.next()?.parse::<u32>().ok()? != kind {
        return None;
    }
    Some(Entity { kind, form, transform, level, colour, status, params: tokens.map(str::to_owned).collect() })
}

fn spherical(entity: &Entity, entities: &[Entity]) -> Option<Sphere> {
    if entity.kind != 120 || entity.params.len() < 4 {
        return None;
    }
    let axis_index = usize::try_from(number(&entity.params[0])? as i64).ok()?;
    let curve_index = usize::try_from(number(&entity.params[1])? as i64).ok()?;
    let start_angle = number(&entity.params[2])?;
    let sweep = number(&entity.params[3])?;
    if start_angle.abs() > 1e-5 || ((sweep - start_angle) - TAU).abs() > 1e-5 {
        return None;
    }
    let axis_entity = entity_at(entities, axis_index)?;
    let curve_entity = entity_at(entities, curve_index)?;
    if axis_entity.kind != 110 || curve_entity.kind != 100 || entity.transform != 0 {
        return None;
    }
    let a = [
        number(axis_entity.params.first()?)?,
        number(axis_entity.params.get(1)?)?,
        number(axis_entity.params.get(2)?)?,
    ];
    let b =
        [number(axis_entity.params.get(3)?)?, number(axis_entity.params.get(4)?)?, number(axis_entity.params.get(5)?)?];
    let (a, b) = (transform_point(a, axis_entity, entities)?, transform_point(b, axis_entity, entities)?);
    let axis_raw = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let axis_len = (axis_raw[0].powi(2) + axis_raw[1].powi(2) + axis_raw[2].powi(2)).sqrt();
    if !(axis_len.is_finite() && axis_len > 0.0) {
        return None;
    }
    let axis = [axis_raw[0] / axis_len, axis_raw[1] / axis_len, axis_raw[2] / axis_len];
    let z = number(curve_entity.params.first()?)?;
    let centre = [number(curve_entity.params.get(1)?)?, number(curve_entity.params.get(2)?)?, z];
    let start = [number(curve_entity.params.get(3)?)?, number(curve_entity.params.get(4)?)?, z];
    let end = [number(curve_entity.params.get(5)?)?, number(curve_entity.params.get(6)?)?, z];
    let centre = transform_point(centre, curve_entity, entities)?;
    let start = transform_point(start, curve_entity, entities)?;
    let end = transform_point(end, curve_entity, entities)?;
    let dx = start[0] - centre[0];
    let dy = start[1] - centre[1];
    let dz = start[2] - centre[2];
    let radius = (dx * dx + dy * dy + dz * dz).sqrt();
    if !(radius.is_finite() && radius > 0.0) {
        return None;
    }
    let along_axis = |point: [f64; 3], origin: [f64; 3]| {
        let v = [point[0] - origin[0], point[1] - origin[1], point[2] - origin[2]];
        let t = v[0] * axis[0] + v[1] * axis[1] + v[2] * axis[2];
        let near = [origin[0] + t * axis[0], origin[1] + t * axis[1], origin[2] + t * axis[2]];
        let off = [point[0] - near[0], point[1] - near[1], point[2] - near[2]];
        (off[0] * off[0] + off[1] * off[1] + off[2] * off[2]).sqrt()
    };
    if along_axis(start, a) > 1e-5 || along_axis(end, a) > 1e-5 {
        return None;
    }
    // The generatrix circle's centre must lie on the axis; that point is the sphere's centre.
    let ac = [centre[0] - a[0], centre[1] - a[1], centre[2] - a[2]];
    let along = ac[0] * axis[0] + ac[1] * axis[1] + ac[2] * axis[2];
    let nearest = [a[0] + along * axis[0], a[1] + along * axis[1], a[2] + along * axis[2]];
    let off = [centre[0] - nearest[0], centre[1] - nearest[1], centre[2] - nearest[2]];
    if (off[0] * off[0] + off[1] * off[1] + off[2] * off[2]).sqrt() > 1e-5 {
        return None;
    }
    Some(Sphere { center: nearest, axis, radius })
}

fn entity_at(entities: &[Entity], sequence: usize) -> Option<&Entity> {
    if sequence == 0 || sequence.is_multiple_of(2) {
        return None;
    }
    entities.get((sequence - 1) / 2)
}

fn transform_point(point: [f64; 3], entity: &Entity, entities: &[Entity]) -> Option<[f64; 3]> {
    let mut result = point;
    let mut transform = entity.transform;
    for _ in 0..8 {
        if transform == 0 {
            return Some(result);
        }
        let matrix = entity_at(entities, transform)?;
        if matrix.kind != 124 || matrix.params.len() < 12 {
            return None;
        }
        let value = |at: usize| number(matrix.params.get(at)?);
        let rows =
            [[value(0)?, value(1)?, value(2)?], [value(4)?, value(5)?, value(6)?], [value(8)?, value(9)?, value(10)?]];
        let shift = [value(3)?, value(7)?, value(11)?];
        result = std::array::from_fn(|row| {
            rows[row][0] * result[0] + rows[row][1] * result[1] + rows[row][2] * result[2] + shift[row]
        });
        transform = matrix.transform;
    }
    None
}

fn point_entity(kind: u32, _sequence: usize, params: Vec<String>) -> Entity {
    Entity { kind, form: 0, transform: 0, level: 0, colour: 0, status: 0, params }
}

fn d_pair(entity: &Entity, start: usize, count: usize) -> (String, String) {
    let field = |value: i64| format!("{:>8}", value.to_string());
    let first = format!(
        "{}{}{}{}{}{}{}{}{}",
        field(i64::from(entity.kind)),
        field(start as i64),
        field(0),
        field(0),
        field(entity.level),
        field(0),
        field(entity.transform as i64),
        field(0),
        field(entity.status)
    );
    let second = format!(
        "{}{}{}{}{}{}{}{}",
        field(i64::from(entity.kind)),
        field(0),
        field(entity.colour),
        field(count as i64),
        field(i64::from(entity.form)),
        field(0),
        field(0),
        " ".repeat(16)
    );
    (first, second)
}

fn number(text: &str) -> Option<f64> {
    let normal = text.trim().replace(['D', 'd'], "E");
    let value: f64 = normal.parse().ok()?;
    value.is_finite().then_some(value)
}

fn round_token(token: &str) -> String {
    let trimmed = token.trim();
    if !trimmed.bytes().any(|b| matches!(b, b'.' | b'e' | b'E' | b'd' | b'D')) {
        return trimmed.to_owned();
    }
    let Some(value) = number(trimmed) else {
        return trimmed.to_owned();
    };
    let rounded = (value * 1e9).round() / 1e9;
    if rounded == 0.0 {
        "0".into()
    } else if (rounded - rounded.round()).abs() < 1e-12 {
        format!("{}", rounded.round() as i64)
    } else {
        format!("{rounded:.9}").trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn snap_turn(token: &str) -> String {
    let trimmed = token.trim();
    if !trimmed.bytes().any(|b| matches!(b, b'.' | b'e' | b'E' | b'd' | b'D')) {
        return trimmed.to_owned();
    }
    let Some(value) = number(trimmed) else {
        return trimmed.to_owned();
    };
    if value.abs() < 1e-9 {
        "0".into()
    } else if (value - 1.0).abs() < 1e-9 {
        "1".into()
    } else if (value + 1.0).abs() < 1e-9 {
        "-1".into()
    } else {
        trimmed.to_owned()
    }
}

fn text_number(value: f64) -> String {
    format!("{value:?}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_keeps_small_decimal_noise_out_of_trim_boundaries() {
        assert_eq!(round_token("-0.0000000000000029391523"), "0");
        assert_eq!(round_token("6.283185307179586"), "6.283185307");
        assert_eq!(round_token("12.0"), "12");
        assert_eq!(round_token("0"), "0");
        assert_eq!(snap_turn("-2.449293598e-16"), "0");
        assert_eq!(snap_turn("-0.7071067811865475"), "-0.7071067811865475");
    }
}
