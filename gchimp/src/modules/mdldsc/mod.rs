//! Shamelessly written by Gemini

pub mod constants;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use common::{constants::NoRenderTexture, img_stuffs::GoldSrcBmp};
use earcutr::earcut;
use glam::{DVec2, DVec3};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::overlay::FloatOverlay;
use map::Map;
use mdl::{Mdl, TextureFlag};
use smd::{Triangle, Vertex};
use studiomdl::StudioMdl;
use tracing::{info, warn};

use crate::{
    gchimp_info::GchimpInfo,
    modules::mdldsc::constants::{
        MDLDSC_ATTR_OUTPUT, MDLDSC_ATTR_SHADOW_GROW, MDLDSC_ATTR_SHADOW_OFFSET, MDLDSC_ATTR_SUN,
        MDLDSC_CLASSNAME,
    },
    utils::{
        map_stuffs::map_to_triangulated_smd, misc::parse_triplet,
        smd_stuffs::maybe_split_triangles, wad_stuffs::SimpleWad,
    },
};

#[derive(Clone, Debug)]
pub struct ShadowOptions {
    /// Small offset along the receiver normal to prevent self-shadowing on shared edges.
    pub plane_bias: f64,
    /// Small depth epsilon along the sun direction.
    pub depth_eps: f64,
    /// Discard resulting triangles smaller than this 3D area.
    pub min_area: f64,
    /// If true, both front- and back-facing faces cast shadows (needed for open/single-sided meshes).
    /// If false, only sun-facing faces cast shadows (faster, valid for closed solids).
    pub two_sided_casters: bool,
    /// If true, output 3-vertex triangles (triangulates holes/n-gons via earcutr).
    pub triangulate: bool,
}

impl Default for ShadowOptions {
    fn default() -> Self {
        Self {
            plane_bias: 1e-5,
            depth_eps: 1e-5,
            min_area: 0.25,
            two_sided_casters: true,
            triangulate: true,
        }
    }
}

/// Orthonormal basis aligned with the directional sun vector.
struct SunBasis {
    right: DVec3,
    up: DVec3,
    /// Unit vector pointing FROM the sun TOWARD the scene.
    forward: DVec3,
}

impl SunBasis {
    fn new(sun_dir: DVec3) -> Self {
        let forward = sun_dir.normalize();
        let ref_up = if forward.y.abs() < 0.99 {
            DVec3::Y
        } else {
            DVec3::Z
        };
        let right = ref_up.cross(forward).normalize();
        let up = forward.cross(right).normalize();
        Self { right, up, forward }
    }

    #[inline]
    fn project_2d(&self, p: DVec3) -> [f64; 2] {
        [p.dot(self.right), p.dot(self.up)]
    }

    #[inline]
    fn depth(&self, p: DVec3) -> f64 {
        p.dot(self.forward)
    }

    /// Cast a ray from 2D sun-space coordinates back onto a 3D plane.
    fn unproject_onto_plane(
        &self,
        uv: [f64; 2],
        plane_point: DVec3,
        plane_normal: DVec3,
    ) -> Option<DVec3> {
        let denom = self.forward.dot(plane_normal);
        if denom.abs() < 1e-12 {
            return None;
        }
        let ray_origin = self.right * uv[0] + self.up * uv[1];
        let t = (plane_point - ray_origin).dot(plane_normal) / denom;
        Some(ray_origin + self.forward * t)
    }
}

struct PreparedFace<'a> {
    tri: &'a Triangle,
    face_normal: DVec3,
    plane_point: DVec3,
    contour_2d: Vec<[f64; 2]>,
    min_2d: [f64; 2],
    max_2d: [f64; 2],
    min_depth: f64,
    max_depth: f64,
    front_facing: bool,
}

/// Signed area of a 2D polygon. Positive = CCW, Negative = CW.
fn signed_area_2d(contour: &[[f64; 2]]) -> f64 {
    let n = contour.len();
    let mut area = 0.0;
    for i in 0..n {
        let a = contour[i];
        let b = contour[(i + 1) % n];
        area += a[0] * b[1] - b[0] * a[1];
    }
    area * 0.5
}

/// Ensures a 2D contour is counter-clockwise (positive signed area)
/// so overlapping caster triangles always union instead of canceling out.
fn ensure_ccw(contour: &mut [[f64; 2]]) {
    if signed_area_2d(contour) < 0.0 {
        contour.reverse();
    }
}

impl<'a> PreparedFace<'a> {
    fn from_triangle(tri: &'a Triangle, basis: &SunBasis) -> Option<Self> {
        if tri.vertices.len() < 3 {
            return None;
        }
        let p0 = tri.vertices[0].pos;
        let p1 = tri.vertices[1].pos;
        let p2 = tri.vertices[2].pos;
        let cross = (p1 - p0).cross(p2 - p0);
        let len = cross.length();
        if len < 1e-12 {
            return None; // Degenerate input triangle
        }
        let face_normal = cross / len;
        let front_facing = face_normal.dot(basis.forward) < -1e-9;

        let mut contour_2d = Vec::with_capacity(tri.vertices.len());
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut min_depth = f64::INFINITY;
        let mut max_depth = f64::NEG_INFINITY;

        for v in &tri.vertices {
            let p2 = basis.project_2d(v.pos);
            let d = basis.depth(v.pos);
            contour_2d.push(p2);
            min_x = min_x.min(p2[0]);
            min_y = min_y.min(p2[1]);
            max_x = max_x.max(p2[0]);
            max_y = max_y.max(p2[1]);
            min_depth = min_depth.min(d);
            max_depth = max_depth.max(d);
        }

        ensure_ccw(&mut contour_2d);

        Some(Self {
            tri,
            face_normal,
            plane_point: p0,
            contour_2d,
            min_2d: [min_x, min_y],
            max_2d: [max_x, max_y],
            min_depth,
            max_depth,
            front_facing,
        })
    }

    #[inline]
    fn overlaps_2d(&self, other: &PreparedFace<'_>) -> bool {
        self.min_2d[0] <= other.max_2d[0]
            && self.max_2d[0] >= other.min_2d[0]
            && self.min_2d[1] <= other.max_2d[1]
            && self.max_2d[1] >= other.min_2d[1]
    }
}

/// Sutherland-Hodgman clip of a 3D polygon against the sun-facing half-space
/// of a front-facing receiver plane: `(p - plane_point).dot(plane_normal) >= bias`.
fn clip_to_sun_side(
    verts: &[Vertex],
    plane_point: DVec3,
    plane_normal: DVec3,
    bias: f64,
) -> Vec<DVec3> {
    let n = verts.len();
    if n < 3 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n + 1);
    let mut prev = verts[n - 1].pos;
    let mut prev_d = (prev - plane_point).dot(plane_normal) - bias;

    for v in verts {
        let curr = v.pos;
        let curr_d = (curr - plane_point).dot(plane_normal) - bias;
        let prev_in = prev_d >= 0.0;
        let curr_in = curr_d >= 0.0;

        if curr_in {
            if !prev_in {
                let t = prev_d / (prev_d - curr_d);
                out.push(prev + (curr - prev) * t);
            }
            out.push(curr);
        } else if prev_in {
            let t = prev_d / (prev_d - curr_d);
            out.push(prev + (curr - prev) * t);
        }

        prev = curr;
        prev_d = curr_d;
    }

    out
}

/// Compute barycentric weights for point `p` on triangle `(a, b, c)`.
fn barycentric(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> (f64, f64, f64) {
    let v0 = b - a;
    let v1 = c - a;
    let v2 = p - a;
    let d00 = v0.dot(v0);
    let d01 = v0.dot(v1);
    let d11 = v1.dot(v1);
    let d20 = v2.dot(v0);
    let d21 = v2.dot(v1);
    let denom = d00 * d11 - d01 * d01;
    if denom.abs() < 1e-18 {
        return (1.0, 0.0, 0.0);
    }
    let v = (d11 * d20 - d01 * d21) / denom;
    let w = (d00 * d21 - d01 * d20) / denom;
    let u = 1.0 - v - w;
    (u, v, w)
}

/// Rebuild a Vertex on `receiver` at 3D position `pos` using barycentric interpolation.
fn interpolate_vertex(pos: DVec3, receiver: &Triangle) -> Vertex {
    let v0 = &receiver.vertices[0];
    let v1 = &receiver.vertices[1];
    let v2 = &receiver.vertices[2];
    let (u, v, w) = barycentric(pos, v0.pos, v1.pos, v2.pos);
    let norm = (v0.norm * u + v1.norm * v + v2.norm * w).normalize_or_zero();
    let uv = v0.uv * u + v1.uv * v + v2.uv * w;

    Vertex {
        parent: v0.parent,
        pos,
        norm,
        uv,
        source: v0.source.clone(),
    }
}

/// Main entry point: returns all shaded polygons/triangles for a single directional sun.
/// `sun_dir` should point FROM the sun TOWARD the ground (e.g. `DVec3::new(0.4, -1.0, 0.2)`).
pub fn compile_direct_shadows(
    triangles: &[Triangle],
    sun_dir: DVec3,
    options: &ShadowOptions,
) -> Vec<Triangle> {
    println!(
        "sun_dir = {:?} (z should be negative for sun from above)",
        sun_dir
    );

    let basis = SunBasis::new(sun_dir);
    let mut output = Vec::new();
    let mut faces: Vec<PreparedFace<'_>> = Vec::with_capacity(triangles.len());

    // 1. Prepare all faces and immediately emit back-facing (always-shaded) faces.
    for tri in triangles {
        if let Some(face) = PreparedFace::from_triangle(tri, &basis) {
            if !face.front_facing {
                output.push(tri.clone());
            }
            faces.push(face);
        }
    }

    // 2. For every sun-facing receiver, clip against all overlapping closer casters.
    let mut caster_contours: Vec<Vec<[f64; 2]>> = Vec::new();

    for (r_idx, receiver) in faces.iter().enumerate() {
        if !receiver.front_facing {
            continue;
        }

        caster_contours.clear();

        for (c_idx, caster) in faces.iter().enumerate() {
            if c_idx == r_idx {
                continue;
            }
            if !options.two_sided_casters && !caster.front_facing {
                continue;
            }
            // Fast 2D AABB and depth rejection
            if !receiver.overlaps_2d(caster) {
                continue;
            }
            if caster.min_depth >= receiver.max_depth - options.depth_eps {
                continue; // Entirely behind the receiver
            }

            if caster.max_depth <= receiver.min_depth - options.depth_eps {
                // Fast path: caster is strictly closer to the sun than the entire receiver
                caster_contours.push(caster.contour_2d.clone());
            } else {
                // Depth ranges overlap (slanted/intersecting faces):
                // clip caster to the sun-facing side of the receiver's plane first.
                let clipped_3d = clip_to_sun_side(
                    &caster.tri.vertices,
                    receiver.plane_point,
                    receiver.face_normal,
                    options.plane_bias,
                );
                if clipped_3d.len() >= 3 {
                    let mut contour: Vec<[f64; 2]> = clipped_3d
                        .into_iter()
                        .map(|p| basis.project_2d(p))
                        .collect();
                    ensure_ccw(&mut contour);
                    caster_contours.push(contour);
                }
            }
        }

        if caster_contours.is_empty() {
            continue; // Receiver is completely unshadowed
        }

        // Boolean intersection in 2D sun-space: receiver ∩ (∪ casters)
        let subj = [receiver.contour_2d.clone()];
        let shadow_shapes = FloatOverlay::with_subj_and_clip(&subj, &caster_contours)
            .overlay(OverlayRule::Intersect, FillRule::NonZero);

        // 3. Unproject resulting shadow shapes back to 3D on the receiver's plane.
        for shape in shadow_shapes {
            if shape.is_empty() {
                continue;
            }

            if options.triangulate {
                let mut flat_2d: Vec<f64> = Vec::new();
                let mut hole_indices: Vec<usize> = Vec::new();
                let mut verts_3d: Vec<Vertex> = Vec::new();

                for (ring_idx, contour) in shape.iter().enumerate() {
                    // let contour = remove_collinear(contour, 1e-4); // to reduce triangle count, doesnt work
                    if contour.len() < 3 {
                        continue;
                    }
                    if ring_idx > 0 {
                        hole_indices.push(verts_3d.len());
                    }
                    for &pt in contour {
                        if let Some(pos) = basis.unproject_onto_plane(
                            pt,
                            receiver.plane_point,
                            receiver.face_normal,
                        ) {
                            flat_2d.push(pt[0]);
                            flat_2d.push(pt[1]);
                            verts_3d.push(interpolate_vertex(pos, receiver.tri));
                        }
                    }
                }

                if verts_3d.len() < 3 {
                    continue;
                }

                if let Ok(indices) = earcut(&flat_2d, &hole_indices, 2) {
                    for chunk in indices.chunks_exact(3) {
                        let a = &verts_3d[chunk[0]];
                        let b = &verts_3d[chunk[1]];
                        let c = &verts_3d[chunk[2]];
                        let cross = (b.pos - a.pos).cross(c.pos - a.pos);
                        let area = 0.5 * cross.length();
                        if area < options.min_area {
                            continue;
                        }
                        // Preserve receiver winding order
                        let (v1, v2) = if cross.dot(receiver.face_normal) >= 0.0 {
                            (b.clone(), c.clone())
                        } else {
                            (c.clone(), b.clone())
                        };
                        output.push(Triangle {
                            material: receiver.tri.material.clone(),
                            vertices: vec![a.clone(), v1, v2],
                        });
                    }
                }
            } else {
                // Emit outer contour directly as an n-gon (ignores holes)
                let outer = &shape[0];
                if outer.len() < 3 {
                    continue;
                }
                let verts: Vec<Vertex> = outer
                    .iter()
                    .filter_map(|&pt| {
                        basis
                            .unproject_onto_plane(pt, receiver.plane_point, receiver.face_normal)
                            .map(|pos| interpolate_vertex(pos, receiver.tri))
                    })
                    .collect();
                if verts.len() >= 3 {
                    output.push(Triangle {
                        material: receiver.tri.material.clone(),
                        vertices: verts,
                    });
                }
            }
        }
    }

    output
}

pub fn sun_dir_from_angles_deg(pitch: f64, yaw: f64, _roll: f64) -> DVec3 {
    let p = pitch.to_radians();
    let y = yaw.to_radians();

    let (sp, cp) = p.sin_cos();
    let (sy, cy) = y.sin_cos();

    DVec3::new(cp * cy, cp * sy, -sp).normalize()
}

fn quantize_pos(p: DVec3) -> (i64, i64, i64) {
    // 0.01 unit grid merges vertices that sit on the same corner
    const SCALE: f64 = 100.0;
    (
        (p.x * SCALE).round() as i64,
        (p.y * SCALE).round() as i64,
        (p.z * SCALE).round() as i64,
    )
}

/// Pushes shaded triangles outward by `offset` units without cracking outer corners.
pub fn offset_shaded_triangles(triangles: &mut [Triangle], offset: f64) {
    // 1. Collect unique face normals at each shared vertex position.
    let mut normals_at_pos: HashMap<(i64, i64, i64), Vec<DVec3>> = HashMap::new();

    for tri in triangles.iter() {
        if tri.vertices.len() < 3 {
            continue;
        }
        let n = (tri.vertices[1].pos - tri.vertices[0].pos)
            .cross(tri.vertices[2].pos - tri.vertices[0].pos)
            .normalize_or_zero();
        if n == DVec3::ZERO {
            continue;
        }

        for v in &tri.vertices {
            let entry = normals_at_pos.entry(quantize_pos(v.pos)).or_default();
            // Deduplicate coplanar neighbors so tessellation doesn't skew corners
            if !entry.iter().any(|existing| existing.dot(n) > 0.999) {
                entry.push(n);
            }
        }
    }

    // 2. Apply miter-scaled offset at each vertex.
    for tri in triangles.iter_mut() {
        for v in &mut tri.vertices {
            let key = quantize_pos(v.pos);
            if let Some(norms) = normals_at_pos.get(&key) {
                let sum = norms.iter().copied().sum::<DVec3>();
                let avg = sum.normalize_or_zero();
                if avg == DVec3::ZERO {
                    continue;
                }

                // Miter scale keeps perpendicular distance == `offset` on 90° corners.
                // Clamp so very sharp acute wedges don't shoot out into spikes.
                let ref_norm = norms[0];
                let denom = avg.dot(ref_norm).abs().max(0.5);
                let miter_dist = (offset / denom).min(offset * 2.0);

                v.pos += avg * miter_dist;
            }
        }
    }
}

type PosKey = (i64, i64, i64);

fn edge_key(a: PosKey, b: PosKey) -> (PosKey, PosKey) {
    if a <= b { (a, b) } else { (b, a) }
}

fn quantize_normal(n: DVec3) -> (i64, i64, i64) {
    const SCALE: f64 = 100.0;
    (
        (n.x * SCALE).round() as i64,
        (n.y * SCALE).round() as i64,
        (n.z * SCALE).round() as i64,
    )
}

/// Expands ONLY outer boundary edges (edges used by 1 triangle) outward by `grow` units
/// in each face's own plane. Internal shared edges stay untouched.
pub fn grow_boundary_edges(triangles: &mut [Triangle], grow: f64) {
    // 1. Count undirected edges across all shaded triangles.
    let mut edge_counts: HashMap<(PosKey, PosKey), usize> = HashMap::new();

    for tri in triangles.iter() {
        if tri.vertices.len() < 3 {
            continue;
        }
        let n = tri.vertices.len();
        for i in 0..n {
            let a = quantize_pos(tri.vertices[i].pos);
            let b = quantize_pos(tri.vertices[(i + 1) % n].pos);
            if a == b {
                continue;
            }
            *edge_counts.entry(edge_key(a, b)).or_insert(0) += 1;
        }
    }

    // 2. For every boundary edge (count == 1), accumulate outward in-plane push directions
    //    keyed by (vertex position, face normal) so each face only expands in its own plane.
    let mut push_dirs: HashMap<(PosKey, PosKey), Vec<DVec3>> = HashMap::new();

    for tri in triangles.iter() {
        if tri.vertices.len() < 3 {
            continue;
        }
        let face_n = (tri.vertices[1].pos - tri.vertices[0].pos)
            .cross(tri.vertices[2].pos - tri.vertices[0].pos)
            .normalize_or_zero();
        if face_n == DVec3::ZERO {
            continue;
        }
        let n_key = quantize_normal(face_n);

        // Centroid is guaranteed to be on the "inside" side of every edge (for convex/triangulated faces)
        let center =
            tri.vertices.iter().map(|v| v.pos).sum::<DVec3>() / (tri.vertices.len() as f64);
        let len = tri.vertices.len();

        for i in 0..len {
            let va = tri.vertices[i].pos;
            let vb = tri.vertices[(i + 1) % len].pos;
            let ka = quantize_pos(va);
            let kb = quantize_pos(vb);
            if ka == kb {
                continue;
            }
            if edge_counts.get(&edge_key(ka, kb)) != Some(&1) {
                continue; // Internal edge — skip!
            }

            let edge = vb - va;
            let mut out = edge.cross(face_n).normalize_or_zero();
            if out == DVec3::ZERO {
                continue;
            }
            // Ensure `out` points away from the triangle interior
            let mid = (va + vb) * 0.5;
            if out.dot(center - mid) > 0.0 {
                out = -out;
            }

            for k in [ka, kb] {
                let entry = push_dirs.entry((k, n_key)).or_default();
                if !entry.iter().any(|existing| existing.dot(out) > 0.999) {
                    entry.push(out);
                }
            }
        }
    }

    // 3. Apply the outward push (with clamped miter scaling for corners).
    for tri in triangles.iter_mut() {
        if tri.vertices.len() < 3 {
            continue;
        }
        let face_n = (tri.vertices[1].pos - tri.vertices[0].pos)
            .cross(tri.vertices[2].pos - tri.vertices[0].pos)
            .normalize_or_zero();
        if face_n == DVec3::ZERO {
            continue;
        }
        let n_key = quantize_normal(face_n);

        for v in &mut tri.vertices {
            let k = quantize_pos(v.pos);
            if let Some(dirs) = push_dirs.get(&(k, n_key)) {
                let sum = dirs.iter().copied().sum::<DVec3>();
                let avg = sum.normalize_or_zero();
                if avg == DVec3::ZERO {
                    continue;
                }
                let denom = avg.dot(dirs[0]).abs().max(0.5);
                let dist = (grow / denom).min(grow * 2.0);
                v.pos += avg * dist;
            }
        }
    }
}

type PlaneKey = ((i64, i64, i64), i64);

fn make_plane_key(normal: DVec3, d: f64) -> PlaneKey {
    const N_SCALE: f64 = 100.0; // ~0.5° tolerance
    const D_SCALE: f64 = 10.0; // 0.1 unit tolerance
    (
        (
            (normal.x * N_SCALE).round() as i64,
            (normal.y * N_SCALE).round() as i64,
            (normal.z * N_SCALE).round() as i64,
        ),
        (d * D_SCALE).round() as i64,
    )
}

fn plane_basis(normal: DVec3) -> (DVec3, DVec3) {
    let ref_axis = if normal.z.abs() < 0.99 {
        DVec3::Z
    } else {
        DVec3::Y
    };
    let u = ref_axis.cross(normal).normalize();
    let v = normal.cross(u).normalize();
    (u, v)
}

/// Merges overlapping/adjacent shaded triangles that lie on the same plane
/// so there is zero z-fighting or double-darkening on floors and walls.
pub fn merge_coplanar_shadows(triangles: &[Triangle], min_area: f64) -> Vec<Triangle> {
    struct PlaneGroup<'a> {
        normal: DVec3,
        d: f64,
        material: &'a str,
        parent: i32,
        tris: Vec<&'a Triangle>,
    }

    let mut groups: HashMap<PlaneKey, PlaneGroup<'_>> = HashMap::new();

    for tri in triangles {
        if tri.vertices.len() < 3 {
            continue;
        }
        let p0 = tri.vertices[0].pos;
        let normal = (tri.vertices[1].pos - p0)
            .cross(tri.vertices[2].pos - p0)
            .normalize_or_zero();
        if normal == DVec3::ZERO {
            continue;
        }
        let d = normal.dot(p0);
        let key = make_plane_key(normal, d);

        groups
            .entry(key)
            .or_insert_with(|| PlaneGroup {
                normal,
                d,
                material: &tri.material,
                parent: tri.vertices[0].parent,
                tris: Vec::new(),
            })
            .tris
            .push(tri);
    }

    let mut output = Vec::new();

    for group in groups.into_values() {
        let (u, v) = plane_basis(group.normal);
        let plane_origin = group.normal * group.d;

        // Project all triangles on this plane into 2D
        let mut contours: Vec<Vec<[f64; 2]>> = Vec::with_capacity(group.tris.len());
        for tri in &group.tris {
            let mut contour: Vec<[f64; 2]> = tri
                .vertices
                .iter()
                .map(|vert| {
                    let rel = vert.pos - plane_origin;
                    [rel.dot(u), rel.dot(v)]
                })
                .collect();
            ensure_ccw(&mut contour);
            if contour.len() >= 3 {
                contours.push(contour);
            }
        }

        if contours.is_empty() {
            continue;
        }

        // Union all coplanar contours to completely eliminate overlaps
        let empty: &[Vec<[f64; 2]>] = &[];
        let merged = FloatOverlay::with_subj_and_clip(&contours, empty)
            .overlay(OverlayRule::Union, FillRule::NonZero);

        for shape in merged {
            if shape.is_empty() {
                continue;
            }
            let mut flat_2d = Vec::new();
            let mut hole_indices = Vec::new();
            let mut verts_3d = Vec::new();

            for (ring_idx, contour) in shape.iter().enumerate() {
                if contour.len() < 3 {
                    continue;
                }
                if ring_idx > 0 {
                    hole_indices.push(verts_3d.len());
                }
                for &pt in contour {
                    let pos = plane_origin + u * pt[0] + v * pt[1];
                    flat_2d.push(pt[0]);
                    flat_2d.push(pt[1]);
                    verts_3d.push(Vertex {
                        parent: group.parent,
                        pos,
                        norm: group.normal,
                        uv: DVec2::ZERO,
                        source: None,
                    });
                }
            }

            if verts_3d.len() < 3 {
                continue;
            }

            if let Ok(indices) = earcut(&flat_2d, &hole_indices, 2) {
                for chunk in indices.chunks_exact(3) {
                    let a = &verts_3d[chunk[0]];
                    let b = &verts_3d[chunk[1]];
                    let c = &verts_3d[chunk[2]];
                    let cross = (b.pos - a.pos).cross(c.pos - a.pos);
                    if 0.5 * cross.length() < min_area {
                        continue;
                    }
                    let (v1, v2) = if cross.dot(group.normal) >= 0.0 {
                        (b.clone(), c.clone())
                    } else {
                        (c.clone(), b.clone())
                    };
                    output.push(Triangle {
                        material: group.material.to_string(),
                        vertices: vec![a.clone(), v1, v2],
                    });
                }
            }
        }
    }

    output
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum MdlDSCError {
    #[error("Failed to parse \"{}\"", MDLDSC_ATTR_SUN)]
    FailedToParseSun,
    #[error("No \"{}\" specified", MDLDSC_ATTR_OUTPUT)]
    NoOutput,
    #[error("Cannot open map file `{}`", map_path)]
    CannotOpenMap { map_path: String },
    #[error("{msg}")]
    GenericError { msg: String },
}

pub fn compile_map<P>(map_path: P) -> Result<(), MdlDSCError>
where
    P: Into<PathBuf> + AsRef<Path>,
{
    let Ok(mut map) = Map::from_file(map_path.as_ref()) else {
        return Err(MdlDSCError::CannotOpenMap {
            map_path: map_path.as_ref().display().to_string(),
        });
    };

    // find gchimp_info
    let gchimp_info = match GchimpInfo::from_map(&map) {
        Ok(x) => x,
        Err(err) => {
            // if gchimp_info not added, don't return error, just skip the program
            if matches!(err, crate::gchimp_info::GchimpInfoError::NoGchimpInfo) {
                warn!("No gchimp_info found. Skip MdlDSC...");
                return Ok(());
            }

            return Err(MdlDSCError::GenericError {
                msg: err.to_string(),
            })?;
        }
    };

    let Some(entity_idx) = map.get_entity_by_class_name_first(MDLDSC_CLASSNAME) else {
        info!("MdlDSC does not have {} to process", MDLDSC_CLASSNAME);
        return Ok(());
    };

    let entity = &map.entities[entity_idx];

    let Some(sun) = entity
        .attributes
        .get(MDLDSC_ATTR_SUN)
        .and_then(|x| parse_triplet(x).ok())
    else {
        return Err(MdlDSCError::FailedToParseSun);
    };

    let Some(output) = entity.attributes.get(MDLDSC_ATTR_OUTPUT) else {
        return Err(MdlDSCError::NoOutput);
    };

    let entity_origin = entity.origin().unwrap_or(DVec3::ZERO);

    let Ok(mut map2mdl) = map_to_triangulated_smd(&map, &SimpleWad::new(), false, true) else {
        return Err(MdlDSCError::GenericError {
            msg: "Failed Map2Mdl".into(),
        });
    };

    // no render textures are excluded
    map2mdl.retain(|x| !NoRenderTexture.contains(&x.material.as_str()));

    info!("Compiling direct shadow as model");

    let shadow_options = ShadowOptions::default();
    let sun_vec = sun_dir_from_angles_deg(sun[0], sun[1], sun[2]);
    let mut shades = compile_direct_shadows(&map2mdl, sun_vec, &shadow_options);

    let growth_factor = entity
        .attributes
        .get(MDLDSC_ATTR_SHADOW_GROW)
        .and_then(|x| x.parse::<f64>().ok())
        .unwrap_or(0.25);

    let offset_factor = entity
        .attributes
        .get(MDLDSC_ATTR_SHADOW_OFFSET)
        .and_then(|x| x.parse::<f64>().ok())
        .unwrap_or(0.125);

    grow_boundary_edges(&mut shades, growth_factor); // lit edges extraly prior to z fighting step
    shades = merge_coplanar_shadows(&shades, shadow_options.min_area); // overlapping shadow due to growing
    offset_shaded_triangles(&mut shades, offset_factor); // z fighting

    info!("Triangle count {}", shades.len());

    // offset geometry so model origin is exactly where the entity is
    shades.iter_mut().for_each(|tri| {
        tri.vertices.iter_mut().for_each(|x| x.pos -= entity_origin);
    });

    let mdl = triangles_to_model(shades)?;
    let output_path = Path::new(gchimp_info.hl_path())
        .join(gchimp_info.gamedir())
        .join(output);

    info!("Writing {}", output_path.display());

    if let Err(e) = mdl.write_to_file(output_path) {
        return Err(MdlDSCError::GenericError { msg: e.to_string() });
    }

    // change entity classname to hardcoded one so that it can really display model
    info!("Modifying original map to use compiled direct shadow model");
    let entity = &mut map.entities[entity_idx];
    entity
        .classname_mut()
        .map(|x| *x = "cycler_sprite".to_string());
    // no need to change "output" because it "model" and that matches model displaying entity attr

    info!("Writing {}", map_path.as_ref().display().to_string());
    if let Err(err) = map.write(map_path.as_ref()) {
        return Err(MdlDSCError::GenericError {
            msg: err.to_string(),
        });
    }

    Ok(())
}

fn triangles_to_model(triangles: Vec<Triangle>) -> Result<Mdl, MdlDSCError> {
    let mut studiomdl = StudioMdl::new();

    const MATERIAL_NAME: &str = "black";

    let triangles = triangles
        .into_iter()
        .map(|mut tri| {
            tri.material = MATERIAL_NAME.into();

            tri
        })
        .collect();

    let split_triangles = maybe_split_triangles(triangles);

    split_triangles
        .into_iter()
        .enumerate()
        .for_each(|(idx, bodypart)| {
            studiomdl.add_bodypart((format!("body{}", idx), bodypart));
        });

    const TEXTURE_DIMENSION: u32 = 16;

    studiomdl.add_texture((
        "black",
        GoldSrcBmp {
            image: vec![0; (TEXTURE_DIMENSION * TEXTURE_DIMENSION) as usize],
            palette: vec![[0u8; 3]; 8],
            dimensions: (TEXTURE_DIMENSION, TEXTURE_DIMENSION),
        },
        TextureFlag::ADDITIVE,
    ));

    studiomdl.set_model_name("placeholder");

    let res = match studiomdl.compile() {
        Ok(x) => x,
        Err(err) => {
            return Err(MdlDSCError::GenericError {
                msg: err.to_string(),
            });
        }
    };

    Ok(res)
}
