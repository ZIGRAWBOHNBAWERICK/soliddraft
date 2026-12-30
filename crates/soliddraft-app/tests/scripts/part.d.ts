/**
 * What a SolidDraft script can use. Written by `soliddraft script types` from the command list; do
 * not edit it.
 *
 * A script is one TypeScript program. It runs on a copy of the part, and the part changes, as one
 * undo step, only when the script ends without an error. Lengths are millimetres, angles are
 * degrees and Z is up. A command returns the names of what it made; pass those names to later
 * commands, and find faces and edges with part.face, part.faces, part.edge and part.edges.
 */

/**
 * The version of these declarations a script is written for. It goes on the script's first line,
 * by itself: version(1). A script without it runs as version 1.
 */
declare function version(number: 1): void;

/**
 * Declares a size of the part and returns its number: const width = size("width", 40, { min: 10,
 * max: 100, label: "Width" }). It makes a named value in the part. A number outside the limits is
 * refused, and so is one that is not in `choices`. Declare sizes at the top of the script, each
 * once, with the name and the number written in the call, so the app can change the number.
 */
declare function size(
  name: string,
  value: number,
  limits?: {
    /** The least it can be */
    min?: number;
    /** The most it can be */
    max?: number;
    /** The only numbers it can be, such as the sizes of a standard */
    choices?: number[];
    /** What to call it in messages, such as Width */
    label?: string;
  },
): number;

/** The part, and every command that builds or edits it. */
declare const part: Part;

/** Adds a line to what the run reports. `console.log` does the same. */
declare function print(...values: unknown[]): void;

/** The same as `print`. */
declare const console: { log(...values: unknown[]): void };

interface Part {
  /**
   * Removes every feature, so the script builds the part from nothing. Put it before the first
   * command of a script that describes the whole part. It takes the part's materials, named values
   * and configurations away too. The part keeps a script that starts over, and the two stay in
   * step. It can name the part: part.start_over({ name: "Plain washer", size: `M${diameter}` }).
   */
  start_over(input?: {
    /**
     * What the part is called. Its file gets this name; one the user calls otherwise keeps the
     * user's
     */
    name?: string;
    /**
     * Which size it is. The part, parts lists and drawings show it after the name, and it follows
     * the sizes
     */
    size?: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Adds a sketch from all of its geometry, relations and dimensions, in the plane's own
   * coordinates. Save as script writes a sketch drawn by hand this way. part.sketch is shorter for
   * circles, rectangles and slots.
   */
  draw(input: {
    /**
     * Relations and dimensions between the entities. Change a dimension's value to change the
     * sketch
     */
    constraints?: Array<{
      /** Its number, from 1 */
      id: number;
      [more: string]: any;
    }>;
    /** Lines, arcs, circles and other curves */
    entities: Array<{
      /** Its number, from 1 */
      id: number;
      [more: string]: any;
    }>;
    /** Curves that follow the part */
    links?: Record<string, any>[];
    /** Distance from it, mm */
    offset?: number;
    /** Linked patterns */
    patterns?: Record<string, any>[];
    /** top, front, right, a reference plane or a flat face, by name */
    plane: string;
    /** Linked polygons */
    polygons?: Record<string, any>[];
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Adds a feature from its whole definition. Save as script writes a feature this way when no
   * other command says all of it. Use the other commands in a script of your own.
   */
  add(input: {
    /** The body it goes in, from 1 */
    body?: number;
    definition: {
      /** What the feature is, such as extrude */
      type: string;
      [more: string]: any;
    };
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * The one face that matches, such as the top of a feature: part.face({ feature: "Base", side:
   * "top" }). It is an error when none or several match. The same question finds the same ones
   * after an earlier size changes.
   */
  face(input?: {
    /** Only what this feature made, by its name in the tree */
    feature?: string;
    /** Only flat faces that face this way, and of those the outermost */
    side?: "top" | "bottom" | "front" | "back" | "left" | "right";
    /** Only faces of this type */
    surface?: "plane" | "cylinder" | "cone" | "sphere" | "torus" | "spline";
  }): string;

  /** Every face that matches. The same question finds the same ones after an earlier size changes. */
  faces(input?: {
    /** Only what this feature made, by its name in the tree */
    feature?: string;
    /** Only flat faces that face this way, and of those the outermost */
    side?: "top" | "bottom" | "front" | "back" | "left" | "right";
    /** Only faces of this type */
    surface?: "plane" | "cylinder" | "cone" | "sphere" | "torus" | "spline";
  }): string[];

  /**
   * The one edge that matches. It is an error when none or several match. The same question finds
   * the same ones after an earlier size changes.
   */
  edge(input?: {
    /** Only straight edges along this axis */
    along?: "x" | "y" | "z";
    /** Only the edge where these two faces meet. It stays that edge when others come or go */
    between?: string[];
    /** Only edges of this type */
    curve?: "line" | "circle" | "ellipse" | "spline";
    /** Only edges with an end on each of these faces */
    ends_at?: string[];
    /** Only edges around this face, by its name */
    face?: string;
    /** Only what this feature made, by its name in the tree */
    feature?: string;
    /** Only edges that lie flat on the outermost level this way */
    side?: "top" | "bottom" | "front" | "back" | "left" | "right";
  }): string;

  /**
   * Every edge that matches, such as every edge of a hole: part.edges({ feature: "Bore" }). The
   * same question finds the same ones after an earlier size changes.
   */
  edges(input?: {
    /** Only straight edges along this axis */
    along?: "x" | "y" | "z";
    /** Only the edge where these two faces meet. It stays that edge when others come or go */
    between?: string[];
    /** Only edges of this type */
    curve?: "line" | "circle" | "ellipse" | "spline";
    /** Only edges with an end on each of these faces */
    ends_at?: string[];
    /** Only edges around this face, by its name */
    face?: string;
    /** Only what this feature made, by its name in the tree */
    feature?: string;
    /** Only edges that lie flat on the outermost level this way */
    side?: "top" | "bottom" | "front" | "back" | "left" | "right";
  }): string[];

  /**
   * The part's volume, its mass and any bodies that share space, as the part is now. A run reports
   * the same at its end.
   */
  measure_part(): {
    /** Each separate body */
    bodies: Array<{
      /** Set when the volume and mass are estimates of an approximate shape */
      estimate?: string;
      /** Its mass */
      mass_g: number | null;
      /** Its material */
      material: string | null;
      /** The body's name */
      name: string;
      /** Its volume */
      volume_mm3: number | null;
    }>;
    /** Bodies that share space */
    clashes: Array<{
      /** The two bodies */
      bodies: string[];
      /** Set when the volume and mass are estimates of an approximate shape */
      estimate?: string;
      /** How much space they share */
      volume_mm3: number;
    }>;
    /** Set when the volume and mass are estimates of an approximate shape */
    estimate?: string;
    /** The mass of every body together; null until each has a material with a density */
    mass_g: number | null;
    /** Pairs whose shared space can't be worked out */
    not_compared: string[][];
    /** The volume of every body together; null when one can't be measured */
    volume_mm3: number | null;
  };

  /**
   * Sketch on a plane or a planar face. The sketch holds closed shapes (rectangles, circles,
   * straight slots). Shapes may not overlap. Every shape becomes one profile for a later extrude
   * or cut.
   */
  sketch(input: {
    /** Signed distance along the plane or face normal, mm; default 0 */
    offset?: number;
    /**
     * `top` (XY, u=X, v=Y), `front` (XZ, normal -Y, u=X, v=Z), `right` (YZ, u=Y, v=Z), or a planar
     * face's name, such as Boss-Extrude1 · End cap (its u and v are listed by `feature`)
     */
    plane: string;
    /** The closed shapes */
    shapes: Array<{
      /**
       * Centre: [x, y, z] in world coordinates, mm, on the sketch plane; or [u, v] in the plane's
       * own, which stay with it when it moves
       */
      center: number[];
      /** Size along the plane's v direction, mm, greater than 0 */
      height: number;
      shape: "rectangle";
      /** Size along the plane's u direction, mm, greater than 0 */
      width: number;
    } | {
      /**
       * Centre: [x, y, z] in world coordinates, mm, on the sketch plane; or [u, v] in the plane's
       * own, which stay with it when it moves
       */
      center: number[];
      /** Diameter, mm, greater than 0 */
      diameter: number;
      shape: "circle";
    } | {
      /**
       * Second arc centre: [x, y, z] in world coordinates, mm, on the sketch plane; or [u, v] in
       * the plane's own, which stay with it when it moves
       */
      end: number[];
      shape: "slot";
      /**
       * First arc centre: [x, y, z] in world coordinates, mm, on the sketch plane; or [u, v] in
       * the plane's own, which stay with it when it moves
       */
      start: number[];
      /** Width across the slot, mm; the slot's overall length is the centre distance plus the width */
      width: number;
    }>;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Create a sketch using analytic entities and editing tools. Build a sketch from analytic
   * entities and polygon, trim, extend, offset, mirror or pattern operations. Coordinates are u/v
   * on the sketch plane. Entity ids start at 1 in insertion order. Construction entities do not
   * enter profiles. Copies are independent and instance counts include the seed. Extrude the
   * resulting closed profiles with extrude.
   */
  sketch_geometry(input: {
    /** Signed distance along the plane or face normal, mm; default 0 */
    offset?: number;
    /**
     * Sketch tools in order, using u/v plane coordinates in mm. Entity ids start at 1; operations
     * return independent copies. Offset chains use selection walking order. Trim/extend discard
     * target relations.
     */
    operations: Array<{
      a: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      b: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      c: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Exclude from profiles, default false */
      construction?: boolean;
      tool: "perimeter_circle";
    } | {
      center: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Clockwise sweep, default counterclockwise */
      clockwise?: boolean;
      /** Exclude from profiles, default false */
      construction?: boolean;
      end: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      start: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      tool: "centrepoint_arc";
    } | {
      /** Exclude from profiles, default false */
      construction?: boolean;
      end: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      start: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      through: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      tool: "three_point_arc";
    } | {
      /** Exclude from profiles, default false */
      construction?: boolean;
      end: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      from: {
        /** An existing entity id, greater than 0 */
        entity: number;
        /** Point index within its entity, starting at 0 */
        index: number;
      };
      tool: "tangent_arc";
    } | {
      relation: {
        /** An existing entity id, greater than 0 */
        a: number;
        /** An existing entity id, greater than 0 */
        b: number;
        type: "collinear";
      } | {
        /** An existing entity id, greater than 0 */
        a: number;
        /** An existing entity id, greater than 0 */
        b: number;
        type: "coradial";
      } | {
        /** An existing entity id, greater than 0 */
        a: number;
        /** An existing entity id, greater than 0 */
        b: number;
        point: {
          /** An existing entity id, greater than 0 */
          entity: number;
          /** Point index within its entity, starting at 0 */
          index: number;
        };
        type: "intersection";
      } | {
        a: {
          /** An existing entity id, greater than 0 */
          entity: number;
          /** Point index within its entity, starting at 0 */
          index: number;
        };
        /** An existing entity id, greater than 0 */
        axis: number;
        b: {
          /** An existing entity id, greater than 0 */
          entity: number;
          /** Point index within its entity, starting at 0 */
          index: number;
        };
        type: "symmetric_points";
      } | {
        /** An existing entity id, greater than 0 */
        a: number;
        /** An existing entity id, greater than 0 */
        axis: number;
        /** An existing entity id, greater than 0 */
        b: number;
        type: "symmetric_entities";
      } | {
        /** An existing entity id, greater than 0 */
        entity: number;
        type: "fix_entity";
      };
      tool: "relate";
    } | {
      /** An existing entity id, greater than 0 */
      a: number;
      /** An existing entity id, greater than 0 */
      b: number;
      keep_a: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      keep_b: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Positive radius, mm */
      radius: number;
      tool: "fillet";
    } | {
      /** An existing entity id, greater than 0 */
      a: number;
      /** An existing entity id, greater than 0 */
      b: number;
      keep_a: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      keep_b: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      size: {
        /** First positive setback, mm */
        first: number;
        mode: "distances";
        /** Second positive setback, mm */
        second: number;
      } | {
        /** Acute angle to the first line, degrees */
        angle_degrees: number;
        /** First positive setback, mm */
        distance: number;
        mode: "distance_angle";
      };
      tool: "chamfer";
    } | {
      at: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** An existing entity id, greater than 0 */
      entity: number;
      second?: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      tool: "split";
    } | {
      /** Exclude from profiles */
      construction: boolean;
      kind: {
        text: {
          /** Baseline angle in radians, default 0 */
          angle?: number;
          /** Single line, 1 to 256 characters supported by the bundled font */
          content: string;
          /** Bundled Inter font, SIL OFL 1.1 */
          font: "inter_regular" | "inter_medium";
          /** Capital height, 0.01 to 10000 mm */
          height: number;
          position: {
            /** Plane u, mm */
            u: number;
            /** Plane v, mm */
            v: number;
          };
          /** Reflect across the baseline, default false */
          reflected?: boolean;
        };
        type: "text";
      } | {
        /** Fit through points or use their control polygon */
        mode: "fit" | "control";
        /** At least two fit or control points in traversal order */
        points: Array<{
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        }>;
        type: "spline";
      } | {
        p: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        type: "point";
      } | {
        a: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        b: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        type: "line";
      } | {
        center: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        end: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        start: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        type: "arc";
      } | {
        center: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        major: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        minor: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        type: "ellipse";
      } | {
        center: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        end: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        major: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        minor: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        start: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        type: "elliptic_arc";
      } | {
        center: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        /** Positive radius, mm */
        radius: number;
        type: "circle";
      };
      tool: "add";
    } | {
      /** Exclude from profiles */
      construction?: boolean;
      end: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Snap class for the second placement */
      end_filter?: "all" | "point" | "midpoint" | "intersection" | "on" | "axes" | "parallel" | "perpendicular" | "tangent" | "none";
      /** Positive snap reach in mm */
      reach: number;
      start: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Snap class for the first placement */
      start_filter?: "all" | "point" | "midpoint" | "intersection" | "on" | "axes" | "parallel" | "perpendicular" | "tangent" | "none";
      tool: "snapped_line";
    } | {
      center: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Sides from 3 to 1000 */
      sides: number;
      tool: "polygon";
      vertex: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
    } | {
      center: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Construction circle relationship; defaults to inscribed */
      mode?: "inscribed" | "circumscribed";
      point: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Sides from 3 to 1000 */
      sides: number;
      tool: "regular_polygon";
    } | {
      /** An existing entity id, greater than 0 */
      circle: number;
      /** Construction circle relationship */
      mode: "inscribed" | "circumscribed";
      /** Positive construction-circle radius, mm */
      radius: number;
      /** Sides from 3 to 1000 */
      sides: number;
      tool: "edit_polygon";
    } | {
      at: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** An existing entity id, greater than 0 */
      entity: number;
      options?: {
        /** Protect construction targets but retain them as boundaries, default false */
        ignore_construction?: boolean;
        /** Keep removed pieces as guides, default false */
        keep_as_construction?: boolean;
      };
      tool: "trim";
    } | {
      /** An existing entity id, greater than 0 */
      a: number;
      /** An existing entity id, greater than 0 */
      b: number;
      keep_a: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      keep_b: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      options?: {
        /** Protect construction targets but retain them as boundaries, default false */
        ignore_construction?: boolean;
        /** Keep removed pieces as guides, default false */
        keep_as_construction?: boolean;
      };
      tool: "trim_corner";
    } | {
      /** An existing entity id, greater than 0 */
      a: number;
      /** An existing entity id, greater than 0 */
      b: number;
      /** An existing entity id, greater than 0 */
      entity: number;
      options?: {
        /** Protect construction targets but retain them as boundaries, default false */
        ignore_construction?: boolean;
        /** Keep removed pieces as guides, default false */
        keep_as_construction?: boolean;
      };
      /** Remove outside portions when true, otherwise remove the inside interval */
      outside: boolean;
      tool: "trim_bounded";
    } | {
      /** An existing entity id, greater than 0 */
      boundary: number;
      /** Endpoint to extend */
      end: "start" | "end";
      /** An existing entity id, greater than 0 */
      entity: number;
      tool: "extend";
    } | {
      /** Signed distance to the left of the chain, mm */
      distance: number;
      /** Distinct entity ids, in selection order */
      entities: number[];
      options?: {
        /** Offset both sides, default false */
        both_sides?: boolean;
        /** End caps on open chains, default none */
        cap?: "none" | "lines" | "round";
        /** Follow the connected chain from the first seed, default false */
        chain?: boolean;
        /** Keep the originals as guides, default false */
        make_base_construction?: boolean;
      };
      tool: "offset";
    } | {
      /** New signed offset distance, mm */
      distance: number;
      /** An existing offset group constraint id */
      group: number;
      tool: "edit_offset";
    } | {
      /** Points in the order the spline passes them, or lines, arcs and splines along one chain */
      entities: number[];
      /** Largest distance from the points or curves, mm; 0.001 when left out */
      tolerance?: number;
      tool: "fit_spline";
    } | {
      axis: {
        /** Existing axis line id */
        entity: number;
        type: "entity";
      } | {
        end: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        start: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        type: "points";
      };
      /** Distinct entity ids, in selection order */
      entities: number[];
      tool: "mirror_linked";
    } | {
      axis_end: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      axis_start: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Distinct entity ids, in selection order */
      entities: number[];
      tool: "mirror";
    } | {
      /** Distinct entity ids, in selection order */
      entities: number[];
      /**
       * Distinct positions to skip; [0, 0] is the source and cannot be skipped; empty keeps all
       * positions
       */
      skipped?: number[][];
      spec: {
        /** Positions in the first direction, including the source */
        count: number;
        second?: {
          /** Positions in the second direction */
          count: number;
          step: {
            /** Plane u, mm */
            u: number;
            /** Plane v, mm */
            v: number;
          };
        };
        step: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        type: "linear";
      } | {
        /** Angle per step or total span, degrees */
        angle_degrees: number;
        center: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        /** Instances including the seed, from 2 to 1000 */
        count: number;
        /** Distribute across the entire span; a full turn has no repeated endpoint */
        total_angle?: boolean;
        type: "circular";
      };
      tool: "pattern";
    } | {
      /** Retained sketch pattern id */
      group: number;
      /**
       * Distinct positions to skip; [0, 0] is the source and cannot be skipped; empty keeps all
       * positions
       */
      skipped?: number[][];
      spec: {
        /** Positions in the first direction, including the source */
        count: number;
        second?: {
          /** Positions in the second direction */
          count: number;
          step: {
            /** Plane u, mm */
            u: number;
            /** Plane v, mm */
            v: number;
          };
        };
        step: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        type: "linear";
      } | {
        /** Angle per step or total span, degrees */
        angle_degrees: number;
        center: {
          /** Plane u, mm */
          u: number;
          /** Plane v, mm */
          v: number;
        };
        /** Instances including the seed, from 2 to 1000 */
        count: number;
        /** Distribute across the entire span; a full turn has no repeated endpoint */
        total_angle?: boolean;
        type: "circular";
      };
      tool: "edit_pattern";
    } | {
      /** Instances including the seed, from 2 to 1000 */
      count: number;
      /** Distinct entity ids, in selection order */
      entities: number[];
      step: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      tool: "linear_pattern";
    } | {
      /** Signed angle per instance, degrees */
      angle_degrees: number;
      center: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Instances including the seed, from 2 to 1000 */
      count: number;
      /** Distinct entity ids, in selection order */
      entities: number[];
      tool: "circular_pattern";
    } | {
      displacement: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Distinct entity ids, in selection order */
      entities: number[];
      tool: "move";
    } | {
      base: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      displacement: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Distinct entity ids, in selection order */
      entities: number[];
      tool: "copy";
    } | {
      /** Signed rotation, degrees */
      angle_degrees: number;
      center: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Add independent copies, default false */
      copy?: boolean;
      /** Distinct entity ids, in selection order */
      entities: number[];
      tool: "rotate";
    } | {
      base: {
        /** Plane u, mm */
        u: number;
        /** Plane v, mm */
        v: number;
      };
      /** Distinct entity ids, in selection order */
      entities: number[];
      /** Positive uniform scale factor, other than one */
      factor: number;
      tool: "scale";
    }>;
    /** top, front, right, or a planar face name */
    plane: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Add material: extrude a sketch and join it to the part. Every profile of the sketch extrudes
   * along its normal.
   */
  extrude(input: {
    /** Depth, mm, greater than 0 */
    depth: number;
    /** true extrudes against the sketch normal */
    flip: boolean;
    /** false keeps the result as a separate body; default true joins the part */
    merge?: boolean;
    /**
     * The sketch's tree name, or `previous` for the sketch the nearest earlier command of this
     * script made
     */
    sketch: string;
    /**
     * Signed sharp taper in degrees for a blind depth or through all. Positive narrows the
     * material.
     */
    taper?: number;
    /** Stops at the first hit on this face, by name */
    up_to_face?: string;
    /** true stops at the first place the sweep crosses the part's boundary */
    up_to_next?: boolean;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Add or remove material: revolve a sketch about an axis. Revolve a closed meridian sketch about
   * a model-space axis. With `cut` it takes the turned shape out of the part.
   */
  revolve(input: {
    /** Angle in degrees, greater than 0 and at most 360 */
    angle_deg: number;
    /** Nonzero model-space axis direction [x, y, z] */
    axis_direction: number[];
    /** Point on the axis [x, y, z] in model millimetres */
    axis_origin: number[];
    /** true takes the turned shape out of the part; default false adds it */
    cut?: boolean;
    /** false keeps the result as a separate body; default true joins the part */
    merge?: boolean;
    /**
     * The sketch's tree name, or `previous` for the sketch the nearest earlier command of this
     * script made
     */
    sketch: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change a revolution angle. Preserves the sketch and axis. */
  edit_revolve(input: {
    /** Angle in degrees, greater than 0 and at most 360 */
    angle_deg: number;
    /** The feature's tree name, such as Fillet1 */
    feature: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Sweep a closed profile along lines, arcs, a spline or a helix. Sweep a closed sketch along
   * lines and arcs, a fixed spline or a helix. Use one helix segment for a screw sweep. A guide or
   * a twist turns the profile along one line, arc or spline. The profile keeps its placement.
   * `end` is shorthand for one line.
   */
  sweep(input: {
    /** End of a one-line path [x, y, z], mm */
    end?: number[];
    /**
     * A guide path the profile keeps facing: one line, arc or spline that starts beside the
     * profile. Needs a path of one line, arc or spline.
     */
    guide?: {
      /** End of a straight path */
      end?: number[];
      /** Lines, arcs or a spline */
      segments?: Array<{
        /** Normal of the arc's plane */
        axis?: number[];
        /** Point [x, y, z], mm */
        centre?: number[];
        /** Spline control points including both ends */
        control_points?: number[][];
        /** Spline degree */
        degree?: number;
        /** Saved segment identity */
        id?: string;
        /** Line to a point, circular turn or spline */
        kind: "line" | "arc" | "spline";
        /** Clamped knot vector */
        knots?: number[];
        /** Point [x, y, z], mm */
        to?: number[];
        /** Arc turn */
        turn?: "quarter" | "half" | "three_quarter";
        /** One weight per control point */
        weights?: number[];
      }>;
      /** Guide start [x, y, z] */
      start: number[];
    };
    offset?: {
      /** Normal of the plane the offset is measured in; each point keeps its height along it */
      direction: number[];
      /**
       * Signed distance, mm, more than 0.001 either way; positive moves the path to its right seen
       * from the tip of direction
       */
      distance: number;
    };
    /** Keep direction, turn with the path, or rotate about a helix axis */
    orientation?: "fixed" | "follow_path" | "screw";
    /** Lines and arcs, one fixed spline or one helix, instead of `end` */
    segments?: Array<{
      /** Turn axis where this piece doubles back along the last one */
      corner_axis?: number[];
      /** Saved identity: lowercase letters, digits, `_` and `-` */
      id?: string;
      kind: "line";
      /** End [x, y, z], mm */
      to: number[];
    } | {
      /** Total signed rotation in degrees */
      angle: number;
      /** Axis direction */
      axis: number[];
      /** Axis point [x, y, z] in the start plane */
      centre: number[];
      /** Saved identity: lowercase letters, digits, `_` and `-` */
      id?: string;
      kind: "helix";
      /** Total rise in mm */
      rise: number;
    } | {
      /** Control points, including path start and end */
      control_points: number[][];
      /** Polynomial degree, greater than zero */
      degree: number;
      /** Saved identity: lowercase letters, digits, `_` and `-` */
      id?: string;
      kind: "spline";
      /** Nondecreasing clamped knot vector */
      knots: number[];
      /** One weight per control point */
      weights: number[];
    } | {
      /** Normal of the arc's plane; the arc turns counterclockwise about it */
      axis: number[];
      /** Centre [x, y, z], mm */
      centre: number[];
      /** Turn axis where this piece doubles back along the last one */
      corner_axis?: number[];
      /** Saved identity: lowercase letters, digits, `_` and `-` */
      id?: string;
      kind: "arc";
      /** How far the arc turns */
      turn: "quarter" | "half" | "three_quarter";
    }>;
    /**
     * The sketch's tree name, or `previous` for the sketch the nearest earlier command of this
     * script made
     */
    sketch: string;
    /** Path start [x, y, z], mm */
    start: number[];
    /**
     * Signed rotation about the path in degrees, spread evenly along it. Needs a path of one line,
     * arc or spline.
     */
    twist_deg?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Change a sweep path. Preserves the profile. Segments without an `id` keep the saved identity
   * at their position.
   */
  edit_sweep(input: {
    /** Remove the saved guide */
    clear_guide?: boolean;
    /** End of a one-line path [x, y, z], mm */
    end?: number[];
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /**
     * A guide path the profile keeps facing: one line, arc or spline that starts beside the
     * profile. Needs a path of one line, arc or spline.
     */
    guide?: {
      /** End of a straight path */
      end?: number[];
      /** Lines, arcs or a spline */
      segments?: Array<{
        /** Normal of the arc's plane */
        axis?: number[];
        /** Point [x, y, z], mm */
        centre?: number[];
        /** Spline control points including both ends */
        control_points?: number[][];
        /** Spline degree */
        degree?: number;
        /** Saved segment identity */
        id?: string;
        /** Line to a point, circular turn or spline */
        kind: "line" | "arc" | "spline";
        /** Clamped knot vector */
        knots?: number[];
        /** Point [x, y, z], mm */
        to?: number[];
        /** Arc turn */
        turn?: "quarter" | "half" | "three_quarter";
        /** One weight per control point */
        weights?: number[];
      }>;
      /** Guide start [x, y, z] */
      start: number[];
    };
    offset?: {
      /** Normal of the plane the offset is measured in; each point keeps its height along it */
      direction: number[];
      /**
       * Signed distance, mm, more than 0.001 either way; positive moves the path to its right seen
       * from the tip of direction
       */
      distance: number;
    };
    /** Keep direction, turn with the path, or rotate about a helix axis */
    orientation?: "fixed" | "follow_path" | "screw";
    /** Lines and arcs, one fixed spline or one helix, instead of `end` */
    segments?: Array<{
      /** Turn axis where this piece doubles back along the last one */
      corner_axis?: number[];
      /** Saved identity: lowercase letters, digits, `_` and `-` */
      id?: string;
      kind: "line";
      /** End [x, y, z], mm */
      to: number[];
    } | {
      /** Total signed rotation in degrees */
      angle: number;
      /** Axis direction */
      axis: number[];
      /** Axis point [x, y, z] in the start plane */
      centre: number[];
      /** Saved identity: lowercase letters, digits, `_` and `-` */
      id?: string;
      kind: "helix";
      /** Total rise in mm */
      rise: number;
    } | {
      /** Control points, including path start and end */
      control_points: number[][];
      /** Polynomial degree, greater than zero */
      degree: number;
      /** Saved identity: lowercase letters, digits, `_` and `-` */
      id?: string;
      kind: "spline";
      /** Nondecreasing clamped knot vector */
      knots: number[];
      /** One weight per control point */
      weights: number[];
    } | {
      /** Normal of the arc's plane; the arc turns counterclockwise about it */
      axis: number[];
      /** Centre [x, y, z], mm */
      centre: number[];
      /** Turn axis where this piece doubles back along the last one */
      corner_axis?: number[];
      /** Saved identity: lowercase letters, digits, `_` and `-` */
      id?: string;
      kind: "arc";
      /** How far the arc turns */
      turn: "quarter" | "half" | "three_quarter";
    }>;
    /** Path start [x, y, z], mm */
    start: number[];
    /**
     * Signed rotation about the path in degrees, spread evenly along it. Needs a path of one line,
     * arc or spline.
     */
    twist_deg?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Add material: loft through ordered sketch or face profiles. Loft through ordered closed
   * sketches or planar faces. Optionally guide the sides with rails.
   */
  loft(input: {
    /** Two or more profiles in order */
    profiles: string[];
    /** Guides in profile order, each meeting every profile. An empty list clears the guides. */
    rails?: Array<{
      /** End of a straight path */
      end?: number[];
      /** Lines, arcs or a spline */
      segments?: Array<{
        /** Normal of the arc's plane */
        axis?: number[];
        /** Point [x, y, z], mm */
        centre?: number[];
        /** Spline control points including both ends */
        control_points?: number[][];
        /** Spline degree */
        degree?: number;
        /** Saved segment identity */
        id?: string;
        /** Line to a point, circular turn or spline */
        kind: "line" | "arc" | "spline";
        /** Clamped knot vector */
        knots?: number[];
        /** Point [x, y, z], mm */
        to?: number[];
        /** Arc turn */
        turn?: "quarter" | "half" | "three_quarter";
        /** One weight per control point */
        weights?: number[];
      }>;
      /** Guide start [x, y, z] */
      start: number[];
    }>;
    /** How the sides pass between profiles; defaults to ruled */
    shape?: "ruled" | "smooth";
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Change loft profiles or side shape. Change the ordered profiles and side shape of an existing
   * loft.
   */
  edit_loft(input: {
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** Two or more profiles in order */
    profiles: string[];
    /** Guides in profile order, each meeting every profile. An empty list clears the guides. */
    rails?: Array<{
      /** End of a straight path */
      end?: number[];
      /** Lines, arcs or a spline */
      segments?: Array<{
        /** Normal of the arc's plane */
        axis?: number[];
        /** Point [x, y, z], mm */
        centre?: number[];
        /** Spline control points including both ends */
        control_points?: number[][];
        /** Spline degree */
        degree?: number;
        /** Saved segment identity */
        id?: string;
        /** Line to a point, circular turn or spline */
        kind: "line" | "arc" | "spline";
        /** Clamped knot vector */
        knots?: number[];
        /** Point [x, y, z], mm */
        to?: number[];
        /** Arc turn */
        turn?: "quarter" | "half" | "three_quarter";
        /** One weight per control point */
        weights?: number[];
      }>;
      /** Guide start [x, y, z] */
      start: number[];
    }>;
    /** How the sides pass between profiles */
    shape: "ruled" | "smooth";
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Add a freeform shape from a box, a ring or a cage. A smooth body follows a cage of four-sided
   * faces. Start from a box or a ring around the origin, or give a whole cage, then pull it with
   * edit_form. part.feature answers the cage with the numbers of its points and faces. Each face
   * of the body is named after its cage face.
   */
  form(input?: {
    box?: {
      /** Cage faces along x, y and z; one each when left out */
      faces?: number[];
      /** Size along x, y and z, mm */
      size: number[];
    };
    /** A whole cage, as part.feature answers one */
    cage?: {
      /** The lasting number of each face */
      face_ids: number[];
      /** Faces, counter-clockwise seen from outside */
      faces: number[][];
      /** 1 */
      form: number;
      /** The mirrors kept */
      mirror?: Array<{
        /** The axis the plane is square to */
        axis: "x" | "y" | "z";
        /** Positions in points of each point and its image */
        points: number[][];
      }>;
      /** The next unused number */
      next_id: number;
      /** The lasting number of each point */
      point_ids: number[];
      /** The points */
      points: string[][];
      /** Each face a loop made, with the face it was cut from */
      split_from?: number[][];
    };
    /** Keep the two sides matching across these planes */
    mirror?: Array<"x" | "y" | "z">;
    ring?: {
      /** Steps around the ring, 3 or more */
      around: number;
      /** Diameter through the middle of the section, mm */
      diameter: number;
      /** Cage faces across the width and the height; one each when left out */
      faces?: number[];
      /** Height of the section, mm */
      height: number;
      /** Width of the section, mm */
      width: number;
    };
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Pull a freeform shape's cage. Move, turn or scale points, edges and faces, pull faces out, add
   * a loop, keep a mirror or set the overall size, in order. Later cuts and rounds follow.
   */
  edit_form(input: {
    /** A whole cage, as part.feature answers one */
    cage?: {
      /** The lasting number of each face */
      face_ids: number[];
      /** Faces, counter-clockwise seen from outside */
      faces: number[][];
      /** 1 */
      form: number;
      /** The mirrors kept */
      mirror?: Array<{
        /** The axis the plane is square to */
        axis: "x" | "y" | "z";
        /** Positions in points of each point and its image */
        points: number[][];
      }>;
      /** The next unused number */
      next_id: number;
      /** The lasting number of each point */
      point_ids: number[];
      /** The points */
      points: string[][];
      /** Each face a loop made, with the face it was cut from */
      split_from?: number[][];
    };
    /** Changes made in order */
    changes?: Array<{
      /** Point that stays; the middle of what is chosen when left out */
      about?: number[];
      /**
       * move: by. turn: axis, degrees, about. scale: factors, about. place: one point, to.
       * pull_out: faces, distance or by. add_loop: one edge, at. mirror: mirror, on. resize: size
       */
      action: "move" | "turn" | "scale" | "place" | "pull_out" | "add_loop" | "mirror" | "resize";
      /** Where the loop crosses its edge, 0 to 1; half way when left out */
      at?: number;
      /** Direction of the line turned about */
      axis?: number[];
      /** Distance moved along x, y and z, mm */
      by?: number[];
      /** Angle, degrees */
      degrees?: number;
      /** Distance along the faces' own direction, mm; negative goes in */
      distance?: number;
      /** Cage edges, each by its two points */
      edges?: number[][];
      /** Cage faces by number */
      faces?: number[];
      /** Scale along x, y and z */
      factors?: number[];
      /** Mirror */
      mirror?: "x" | "y" | "z";
      /** Whether to keep the mirror */
      on?: boolean;
      /** Cage points by number */
      points?: number[];
      /** Overall size along x, y and z, mm; null keeps one */
      size?: Array<number | null>;
      /** Position, mm */
      to?: number[];
    }>;
    /** The freeform shape's tree name, such as Form1 */
    feature: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Remove material: cut a sketch into the part. Every profile cuts against the sketch normal
   * (into the face it sits on) unless flipped. Several circles in one sketch cut several holes at
   * once.
   */
  cut(input: {
    /** Depth, mm, greater than 0 */
    depth: number;
    /** true cuts along the sketch normal instead of into the face */
    flip: boolean;
    /**
     * The sketch's tree name, or `previous` for the sketch the nearest earlier command of this
     * script made
     */
    sketch: string;
    /**
     * Signed sharp taper in degrees for a blind depth or through all. Positive narrows the
     * material.
     */
    taper?: number;
    /** true cuts through the whole part; depth is then ignored */
    through_all: boolean;
    /** Stops at the first hit on this face, by name */
    up_to_face?: string;
    /** true stops at the first place the sweep crosses the part's boundary */
    up_to_next?: boolean;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Drill holes into a planar face, with a counterbore or countersink. Each point is a hole centre
   * on the face. Holes drill against the face's outward normal. Standard angles: 118 for drill
   * tips; 82, 90 and 100 for countersinks.
   */
  hole(input: {
    counterbore?: {
      /** Depth, mm */
      depth: number;
      /** Diameter, mm */
      diameter: number;
    };
    countersink?: {
      /** Full angle, degrees: 82, 90 or 100 */
      angle: number;
      /** Diameter at the face, mm */
      diameter: number;
    };
    /** Depth, mm; leave out to drill through */
    depth?: number;
    /** Diameter, mm, greater than 0; leave out with a thread to drill its tap drill */
    diameter?: number;
    /** The planar face the holes start on, such as Boss-Extrude1 · End cap */
    face: string;
    /** Hole centres on the face */
    points: number[][];
    thread?: {
      /** Tolerance class; leave out for 6H */
      class?: string;
      /** Thread depth from the face, mm; leave out to thread the whole wall */
      length?: number;
      /** Pitch, mm; leave out for the coarse pitch, such as 1 for M8x1 fine */
      pitch?: number;
      /** ISO metric nominal diameter, mm: 6 for M6, from M1.6 to M64 */
      size: number;
    };
    /** Drill-point angle of a blind hole, degrees, such as 118; leave out for flat */
    tip_angle?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Cut a slot, a recess or a channel along a straight run. Start and end are the centres of the
   * run's ends on the plane. A mounting slot has round ends; recesses and channels have square
   * ends, and a shaped floor needs square ends and a depth.
   */
  slot(input: {
    /** Depth from the plane, mm; omit to cut through a mounting slot or recess */
    depth?: number;
    /** The run's end centre [x, y] in the plane's sketch frame, mm */
    end: number[];
    /** true cuts along the plane's normal instead of against it */
    flip?: boolean;
    /**
     * mounting_slot (round ends, flat floor; the default), recess (square ends, flat floor),
     * rounded_u or half_round (square ends, shaped floor)
     */
    kind?: string;
    /** `top`, `front`, `right`, a reusable plane name, or a planar face's name */
    plane: string;
    /** The floor rounds' radius of a rounded_u slot, mm */
    radius?: number;
    /** The run's start centre [x, y] in the plane's sketch frame, mm */
    start: number[];
    /** Width across the run, mm, greater than 0 */
    width: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Round edges with a circular fillet of one radius. */
  fillet(input: {
    /** The edges */
    edges: string[];
    /** Radius, mm, greater than 0 */
    radius: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Bevel edges with a flat chamfer of one distance. */
  chamfer(input: {
    /** Distance, mm, greater than 0 */
    distance: number;
    /** The edges */
    edges: string[];
    /** Second distance in mm; omit for equal distances */
    other_distance?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Make a terminal lattice. Density is the constant beam radius. */
  lattice(input: {
    /** Export accuracy in millimetres */
    accuracy: number;
    cell: "cubic" | "body_centred" | "face_centred" | "octet";
    /** Cell size in millimetres */
    cell_size: number;
    /** Minimum preserved detail in millimetres */
    min_detail: number;
    /** Density as beam radius in millimetres */
    radius: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change lattice cell, density and output settings. Only supplied settings change. */
  edit_lattice(input: {
    /** Export accuracy in millimetres */
    accuracy?: number;
    cell?: "cubic" | "body_centred" | "face_centred" | "octet";
    /** Cell size in millimetres */
    cell_size?: number;
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** Minimum preserved detail in millimetres */
    min_detail?: number;
    /** Density as beam radius in millimetres */
    radius?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Make a terminal network gyroid. The level is dimensionless, not a thickness, and may be zero
   * or negative.
   */
  gyroid(input: {
    /** Export accuracy in millimetres */
    accuracy: number;
    kind: "network";
    /** Constant dimensionless level of the gyroid function, which may be zero or negative */
    level: number;
    /** Minimum preserved detail in millimetres */
    min_detail: number;
    /** Length of one period in millimetres */
    period: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change gyroid period, level and output settings. Only supplied settings change. */
  edit_gyroid(input: {
    /** Export accuracy in millimetres */
    accuracy?: number;
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** Constant dimensionless level of the gyroid function, which may be zero or negative */
    level?: number;
    /** Minimum preserved detail in millimetres */
    min_detail?: number;
    /** Length of one period in millimetres */
    period?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Union, subtract or intersect two solid bodies. `common` keeps only what both bodies share,
   * `cut` takes one away from the other and `join` makes them one. The result is `body`, and the
   * body named in `with` is used up. Make a second body with merge false. Give `feature` to change
   * a saved combine.
   */
  combine(input: {
    /**
     * The body that becomes the result, by its name or the name of a feature in it. An edit keeps
     * its body
     */
    body?: string;
    /** The name of a combine to change; leave out to add one */
    feature?: string;
    /** What becomes of the two bodies */
    operation: "join" | "cut" | "common";
    /** The body to combine it with, by its name or the name of a feature in it */
    with: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Offset a solid or spline sheet by a signed distance. Positive grows a solid; negative shrinks
   * it. A sheet moves along its surface normals.
   */
  offset(input: {
    /** Signed offset in mm, nonzero; positive grows, negative shrinks */
    distance: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Create a solid from selected faces. Choose faces, thickness and front or back side. */
  thicken(input: {
    /** Select at least one face */
    faces: string[];
    /** front or back */
    side: string;
    thickness: number | {
      linear: {
        /** Part axis */
        axis: "x" | "y" | "z";
        /** Positive thickness at the end in mm */
        end: number;
        /** Start coordinate in mm */
        from: number;
        /** Positive thickness at the start in mm */
        start: number;
        /** End coordinate in mm */
        to: number;
      };
    };
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change an offset distance. Everything after it rebuilds. */
  edit_offset(input: {
    /** Signed offset in mm, nonzero; positive grows, negative shrinks */
    distance: number;
    /** The feature's tree name, such as Fillet1 */
    feature: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change thickness and side. Selected faces stay the same; everything after it rebuilds. */
  edit_thicken(input: {
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** front or back */
    side: string;
    thickness: number | {
      linear: {
        /** Part axis */
        axis: "x" | "y" | "z";
        /** Positive thickness at the end in mm */
        end: number;
        /** Start coordinate in mm */
        from: number;
        /** Positive thickness at the start in mm */
        start: number;
        /** End coordinate in mm */
        to: number;
      };
    };
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Hollow the part, leaving walls of one thickness. Selected faces are left open. An empty list
   * makes a closed shell.
   */
  shell(input: {
    /** true opens every face, which leaves nothing; open_faces must then be empty */
    all_faces?: boolean;
    /** Faces left open; empty for a closed shell */
    open_faces: string[];
    thickness: number | {
      linear: {
        /** Part axis */
        axis: "x" | "y" | "z";
        /** Positive thickness at the end in mm */
        end: number;
        /** Start coordinate in mm */
        from: number;
        /** Positive thickness at the start in mm */
        start: number;
        /** End coordinate in mm */
        to: number;
      };
    };
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Taper faces by an angle about a neutral plane. The pull direction is the neutral plane's
   * normal unless `pull` names an axis, edge or planar face; `reverse` flips it.
   */
  draft(input: {
    /** Draft angle, degrees, between -90 and 90 */
    angle: number;
    /** The faces to tilt */
    faces: string[];
    /** The neutral plane: `top`, `front`, `right`, a reusable plane name, or a planar face's name */
    neutral: string;
    /**
     * The pull direction: `x`, `y` or `z` for an origin axis, a straight or circular edge's name,
     * or a planar face's name for its normal; leave out to pull along the neutral plane's normal
     */
    pull?: string;
    /** true pulls against the pull direction */
    reverse: boolean;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Split the body at a plane, or at the sheet a path sweeps, and keep one side. Keep one side of
   * a plane, or of the sheet a path sweeps along a direction. Supply a feature name to edit the
   * split.
   */
  split(input: {
    /** The direction the path sweeps along, both ways */
    direction?: number[];
    /** Name of the feature to edit. Omit to add a new feature. */
    feature?: string;
    /**
     * Keep the side the normal points to; for a path, its direction crossed with the sweep
     * direction
     */
    keep_above: boolean;
    /** Plane normal */
    normal?: number[];
    /** The path, or its offset, whose sheet cuts the body */
    path?: {
      /** End of a straight path */
      end?: number[];
      offset?: {
        /** Normal of the plane the offset is measured in; each point keeps its height along it */
        direction: number[];
        /**
         * Signed distance, mm, more than 0.001 either way; positive moves the path to its right
         * seen from the tip of direction
         */
        distance: number;
      };
      /** Lines, arcs or a spline */
      segments?: Array<{
        /** Normal of the arc's plane */
        axis?: number[];
        /** Point [x, y, z], mm */
        centre?: number[];
        /** Spline control points including both ends */
        control_points?: number[][];
        /** Spline degree */
        degree?: number;
        /** Saved segment identity */
        id?: string;
        /** Line to a point, circular turn or spline */
        kind: "line" | "arc" | "spline";
        /** Clamped knot vector */
        knots?: number[];
        /** Point [x, y, z], mm */
        to?: number[];
        /** Arc turn */
        turn?: "quarter" | "half" | "three_quarter";
        /** One weight per control point */
        weights?: number[];
      }>;
      /** Path start [x, y, z] */
      start: number[];
    };
    /** Point on the plane in mm; give it with normal, or give path and direction */
    point?: number[];
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Divide faces where another body or a path meets them. Imprint the active body with a second
   * body, or with a path that lies on its faces or is projected along a direction. Both bodies
   * remain available.
   */
  imprint(input?: {
    /** Project the path along this direction, both ways */
    direction?: number[];
    /**
     * Faces the projection divides; every face it meets when empty. An edit that leaves them out
     * keeps its faces
     */
    faces?: string[];
    /** Name of the feature to edit. Omit to add a new feature. */
    feature?: string;
    /** Curves lying on the body's faces, or projected along direction; or their offset */
    path?: {
      /** End of a straight path */
      end?: number[];
      offset?: {
        /** Normal of the plane the offset is measured in; each point keeps its height along it */
        direction: number[];
        /**
         * Signed distance, mm, more than 0.001 either way; positive moves the path to its right
         * seen from the tip of direction
         */
        distance: number;
      };
      /** Lines, arcs or a spline */
      segments?: Array<{
        /** Normal of the arc's plane */
        axis?: number[];
        /** Point [x, y, z], mm */
        centre?: number[];
        /** Spline control points including both ends */
        control_points?: number[][];
        /** Spline degree */
        degree?: number;
        /** Saved segment identity */
        id?: string;
        /** Line to a point, circular turn or spline */
        kind: "line" | "arc" | "spline";
        /** Clamped knot vector */
        knots?: number[];
        /** Point [x, y, z], mm */
        to?: number[];
        /** Arc turn */
        turn?: "quarter" | "half" | "three_quarter";
        /** One weight per control point */
        weights?: number[];
      }>;
      /** Path start [x, y, z] */
      start: number[];
    };
    /** Stable body key of the imprint tool; or give a path */
    tool_body?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Extend a spline sheet beyond a boundary. Extend a spline sheet to a new U or V parameter
   * outside the current range.
   */
  extend_surface(input: {
    /** Extend V instead of U */
    along_v: boolean;
    /** Name of the feature to edit. Omit to add a new feature. */
    feature?: string;
    /** Boundary parameter outside the current range */
    target: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Lay a sketch onto a face: raised off it, sunk into it or drawn on it. Lay a sketch's closed
   * region onto a face of the active body by arc length: a flat face, or a whole round face, with
   * the sketch on a plane parallel to its axis. Emboss raises it, deboss sinks it, by height;
   * scribe draws it on the face. Supply a feature name to edit the wrap.
   */
  wrap(input: {
    /**
     * Full face label of a flat face, or of a whole round face, of the active body; an edit that
     * leaves it out keeps the face it has
     */
    face?: string;
    /** Name of the feature to edit. Omit to add a new feature. */
    feature?: string;
    /** How far an emboss rises or a deboss sinks, in mm; a scribe has none */
    height?: number;
    /** Raise it, sink it or draw it on the face; emboss by default */
    mode?: "emboss" | "deboss" | "scribe";
    /**
     * The sketch's tree name, or `previous` for the sketch the nearest earlier command of this
     * script made
     */
    sketch: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Fill a closed path with a sheet, or fill a face of the body again. Fill a closed path of three
   * or more lines and quarter-turn arcs with a sheet, a body of its own, or leave out one face of
   * the active body, bounded by four lines and arcs, and fill it again. Supply a feature name to
   * edit the fill; it keeps its kind.
   */
  fill(input?: {
    /** Full face label of the active body's face to fill again; or give a path */
    face?: string;
    /** Name of the feature to edit. Omit to add a new feature. */
    feature?: string;
    /**
     * Three or more lines and quarter-turn arcs that end at the start; the fill is a body of its
     * own
     */
    path?: {
      /** End of a straight path */
      end?: number[];
      /** Lines, arcs or a spline */
      segments?: Array<{
        /** Normal of the arc's plane */
        axis?: number[];
        /** Point [x, y, z], mm */
        centre?: number[];
        /** Spline control points including both ends */
        control_points?: number[][];
        /** Spline degree */
        degree?: number;
        /** Saved segment identity */
        id?: string;
        /** Line to a point, circular turn or spline */
        kind: "line" | "arc" | "spline";
        /** Clamped knot vector */
        knots?: number[];
        /** Point [x, y, z], mm */
        to?: number[];
        /** Arc turn */
        turn?: "quarter" | "half" | "three_quarter";
        /** One weight per control point */
        weights?: number[];
      }>;
      /** Path start [x, y, z] */
      start: number[];
    };
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Bend the body around an axis. Bend about the given axis, toward the neutral plane at the
   * specified radius.
   */
  bend(input: {
    /** Axis direction */
    axis: number[];
    /** Name of the feature to edit. Omit to add a new feature. */
    feature?: string;
    /** Axis point in mm */
    point: number[];
    /** Neutral radius in mm */
    radius: number;
    /** Direction perpendicular to the axis */
    toward: number[];
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Twist the body along an axis. Twist around the axis by a signed angle over a reference length. */
  twist(input: {
    /** Signed angle in degrees */
    angle: number;
    /** Axis direction */
    axis: number[];
    /** Name of the feature to edit. Omit to add a new feature. */
    feature?: string;
    /** Reference length in mm */
    length: number;
    /** Axis point in mm */
    point: number[];
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Repeat a feature or body along a direction. Repeat the named source feature, or omit source to
   * copy the body.
   */
  linear_pattern(input: {
    /** Copies including the original, at least 2 */
    count: number;
    /** Direction [x, y, z] */
    direction: number[];
    /** Rows including the original's, at least 1 */
    second_count?: number;
    /** A grid's second direction [x, y, z] */
    second_direction?: number[];
    /** Distance between a grid's rows, mm, greater than 0 */
    second_spacing?: number;
    /** Copies to leave out; the original [0, 0] stays */
    skip?: number[][];
    /** Feature name to repeat; omit or use body to copy the whole body */
    source?: string;
    /** Distance between copies, mm, greater than 0 */
    spacing: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Repeat a feature or body around an axis. Repeat the named source feature, or omit source to
   * copy the body.
   */
  circular_pattern(input: {
    /** Angle between copies, degrees */
    angle: number;
    /** Axis direction [x, y, z] */
    axis_direction: number[];
    /**
     * A point on the axis: [x, y, z] in world coordinates, mm, on the sketch plane; or [u, v] in
     * the plane's own, which stay with it when it moves
     */
    axis_origin: number[];
    /** Copies including the original, at least 2 */
    count: number;
    /** Feature name to repeat; omit or use body to copy the whole body */
    source?: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Mirror features, or the whole body, in a plane. Mirror the named features, or omit features to
   * mirror the whole body.
   */
  mirror(input: {
    /**
     * Bosses, cuts, holes, chamfers or rounds to mirror, which needs keep_original true; empty
     * mirrors the whole body, left out does the same
     */
    features?: string[];
    /** true unites the reflection with the original */
    keep_original: boolean;
    /** `top`, `front`, `right`, a reusable plane name, or a planar face's name */
    plane: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Add a reference plane. Create a reusable plane offset from a reference plane or planar face. */
  reference_plane(input: {
    /** Signed distance along the source normal, in millimetres */
    offset: number;
    /** Origin plane, reusable plane name, or planar face name */
    plane: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change a reference plane's source and offset. */
  edit_reference_plane(input: {
    /** Reference plane feature name */
    feature: string;
    /** Signed distance along the source normal, in millimetres */
    offset: number;
    /** Origin plane, reusable plane name, or planar face name */
    plane: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Create or change a named value. Values drive bound dimensions; cycles and incompatible units
   * are refused.
   */
  set_value(input: {
    /** Expression in document units */
    expression: string;
    /** Value identifier */
    name: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Drive a dimension or extrusion depth with an expression. Choose a sketch dimension or an
   * extrusion depth.
   */
  drive(input: {
    /** Dimension number from 1 */
    dimension?: number;
    /** Driver expression */
    expression: string;
    /** Extrude name */
    feature?: string;
    /**
     * The size to drive: depth, or another size of the feature, such as radius, diameter or
     * spacing
     */
    parameter?: string;
    /** Sketch name */
    sketch?: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Rename a value and its references. Expressions keep their references when a value is renamed. */
  rename_value(input: {
    /** Existing value name */
    name: string;
    /** New identifier */
    to: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Suppress a feature, so the part rebuilds without it, or restore it. */
  suppress(input: {
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** true suppresses, false restores */
    suppressed: boolean;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Remove a feature from the tree, with the sketch it consumes. */
  delete_feature(input: {
    /** The feature's tree name, such as Fillet1 */
    feature: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change an extrude's depth or direction. Everything after it rebuilds. */
  edit_extrude(input: {
    /** Depth, mm, greater than 0 */
    depth: number;
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** true extrudes against the sketch normal */
    flip: boolean;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change a cut's end condition. Everything after it rebuilds. */
  edit_cut(input: {
    /** Depth, mm, greater than 0 */
    depth: number;
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** true cuts along the sketch normal */
    flip: boolean;
    /** true cuts through the whole part */
    through_all: boolean;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change a fillet's radius. */
  edit_fillet(input: {
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** Radius, mm, greater than 0 */
    radius: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change a chamfer's distance. */
  edit_chamfer(input: {
    /** Distance, mm, greater than 0 */
    distance: number;
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** Second distance in mm; omit for equal distances */
    other_distance?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change a hole's diameter, depth and countersink. Everything after it rebuilds. */
  edit_hole(input: {
    countersink?: {
      /** Full angle, degrees: 82, 90 or 100 */
      angle: number;
      /** Diameter at the face, mm */
      diameter: number;
    };
    /** Depth, mm; leave out to drill through */
    depth?: number;
    /** Diameter, mm, greater than 0; leave out to keep it or drill a new thread's tap drill */
    diameter?: number;
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** true takes the thread out */
    plain?: boolean;
    thread?: {
      /** Tolerance class; leave out for 6H */
      class?: string;
      /** Thread depth from the face, mm; leave out to thread the whole wall */
      length?: number;
      /** Pitch, mm; leave out for the coarse pitch, such as 1 for M8x1 fine */
      pitch?: number;
      /** ISO metric nominal diameter, mm: 6 for M6, from M1.6 to M64 */
      size: number;
    };
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change a pattern's copies and spacing or angle. Everything after it rebuilds. */
  edit_pattern(input: {
    /** Copies including the original, at least 2 */
    count: number;
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** Rows including the original's, at least 1 */
    second_count?: number;
    /** A grid's second direction [x, y, z] */
    second_direction?: number[];
    /** Distance between a grid's rows, mm, greater than 0 */
    second_spacing?: number;
    /** Copies to leave out; the original [0, 0] stays */
    skip?: number[][];
    /** Feature name to repeat; body copies the whole body; omit to retain */
    source?: string;
    /** Spacing in mm for a linear pattern, angle in degrees for a circular one */
    step: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change what a mirror copies or whether it keeps the original. */
  edit_mirror(input: {
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /**
     * Bosses, cuts, holes, chamfers or rounds to mirror, which needs keep_original true; empty
     * mirrors the whole body, left out keeps the mirror's choice
     */
    features?: string[];
    /** true unites the reflection with the original */
    keep_original: boolean;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change a shell's wall thickness. The openings are retained; everything after it rebuilds. */
  edit_shell(input: {
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    thickness: number | {
      linear: {
        /** Part axis */
        axis: "x" | "y" | "z";
        /** Positive thickness at the end in mm */
        end: number;
        /** Start coordinate in mm */
        from: number;
        /** Positive thickness at the start in mm */
        start: number;
        /** End coordinate in mm */
        to: number;
      };
    };
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change a draft's angle or pull direction. Everything after it rebuilds. */
  edit_draft(input: {
    /** Draft angle, degrees */
    angle: number;
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /**
     * New pull direction as `draft` takes it, or `neutral` for the neutral plane's normal; leave
     * out to keep it
     */
    pull?: string;
    /** true pulls against the pull direction; leave out to keep it */
    reverse?: boolean;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Add an inactive configuration row. Adds a row with no overrides and keeps the selected row. */
  add_configuration(input: {
    /** Configuration name */
    name: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Set one named-value override. Checks the row's units and cycles before applying the override. */
  set_configuration_value(input: {
    /** Non-default configuration name */
    configuration: string;
    /** Value expression */
    expression: string;
    /** Existing named value */
    name: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Select and rebuild a configuration. */
  activate_configuration(input: {
    /** Configuration name */
    name: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Start a sheet metal part from a sketch. A closed outline makes a flat plate. An open chain of
   * lines makes a strip with a bend at each corner and needs a width. A part has one base flange,
   * and its thickness, inside radius and K factor or bend table hold for every flange.
   */
  base_flange(input: {
    /** Measured bends, which replace the K factor */
    bend_table?: {
      /**
       * deduction, the default: how much shorter the flat sheet is than the two outside lengths.
       * allowance: the flat length the bend takes up
       */
      measure?: "deduction" | "allowance";
      /** One row per measured bend */
      rows: Array<{
        /** How far the sheet is bent, in degrees; 90 for a square corner */
        angle: number;
        /** Inside radius, mm */
        radius: number;
        /** Sheet thickness, mm */
        thickness: number;
        /** The deduction or allowance, mm */
        value: number;
      }>;
    };
    /** true puts the thickness on the other side of the sketch */
    flip?: boolean;
    /** K factor from 0 to 1; 0.44 when left out of a new part */
    k_factor?: number;
    /** Inside bend radius for the whole part, mm, greater than 0 */
    radius: number;
    /** The sketch's name, or `previous` for the sketch an earlier line made */
    sketch: string;
    /** Sheet thickness for the whole part, mm, greater than 0 */
    thickness: number;
    /** Width of an open profile's strip along the sketch normal, mm */
    width?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Change the sheet settings of a sheet metal part. Only supplied settings change. Every flange
   * and the flat pattern follow.
   */
  edit_base_flange(input: {
    /** Measured bends, which replace the K factor */
    bend_table?: {
      /**
       * deduction, the default: how much shorter the flat sheet is than the two outside lengths.
       * allowance: the flat length the bend takes up
       */
      measure?: "deduction" | "allowance";
      /** One row per measured bend */
      rows: Array<{
        /** How far the sheet is bent, in degrees; 90 for a square corner */
        angle: number;
        /** Inside radius, mm */
        radius: number;
        /** Sheet thickness, mm */
        thickness: number;
        /** The deduction or allowance, mm */
        value: number;
      }>;
    };
    /** true removes the bend table, so the K factor counts again */
    clear_bend_table?: boolean;
    /** The base flange's name */
    feature: string;
    /** true puts the thickness on the other side of the sketch */
    flip?: boolean;
    /** K factor from 0 to 1; 0.44 when left out of a new part */
    k_factor?: number;
    /** Inside bend radius for the whole part, mm, greater than 0 */
    radius?: number;
    /** Sheet thickness for the whole part, mm, greater than 0 */
    thickness?: number;
    /** Width of an open profile's strip along the sketch normal, mm */
    width?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Fold a flange from a straight edge of the sheet. Name the edge with `edge` or `between`. The
   * flange folds towards the face the edge is on.
   */
  edge_flange(input: {
    /** How far the sheet is bent, in degrees; 90 when left out */
    angle?: number;
    /** Instead of `edge`: the two faces that meet at the edge */
    between?: string[];
    /** A straight outside edge's name, on the face to fold towards */
    edge?: string;
    /** true folds away from the face the edge is on */
    flip?: boolean;
    /** Flange length, mm, greater than 0 */
    length: number;
    /**
     * What length measures. outside, the default: to the outside of the bend. flat: only the
     * straight part
     */
    length_from?: "outside" | "flat";
    /**
     * Where the flange starts, mm from the edge's left end, seen from the base flange's upper side
     * with the flange pointing away
     */
    offset?: number;
    /** Inside radius, mm, when it is not the part's */
    radius?: number;
    /**
     * The square notch at each end that has sheet beside it; sized from the thickness when left
     * out
     */
    relief?: {
      /** In from the edge, mm; past the start of the bend */
      depth: number;
      /** Across the edge, mm */
      width: number;
    };
    /**
     * How far in from the edge the bend starts, mm; left out, the outside of the part stays at the
     * edge
     */
    setback?: number;
    /** Width along the edge, mm; the rest of the edge when left out */
    width?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change an edge flange's size, angle, position or relief. Only supplied settings change. */
  edit_edge_flange(input: {
    /** How far the sheet is bent, in degrees; 90 when left out */
    angle?: number;
    /** Instead of `edge`: the two faces that meet at the edge */
    between?: string[];
    /** Another edge to fold from */
    edge?: string;
    /** The edge flange's name */
    feature: string;
    /** true folds away from the face the edge is on */
    flip?: boolean;
    /** Flange length, mm, greater than 0 */
    length?: number;
    /**
     * What length measures. outside, the default: to the outside of the bend. flat: only the
     * straight part
     */
    length_from?: "outside" | "flat";
    /**
     * Where the flange starts, mm from the edge's left end, seen from the base flange's upper side
     * with the flange pointing away
     */
    offset?: number;
    /** Inside radius, mm, when it is not the part's */
    radius?: number;
    /**
     * The square notch at each end that has sheet beside it; sized from the thickness when left
     * out
     */
    relief?: {
      /** In from the edge, mm; past the start of the bend */
      depth: number;
      /** Across the edge, mm */
      width: number;
    };
    /** Settings to put back to what they are when left out of a new flange */
    reset?: Array<"radius" | "width" | "setback" | "relief">;
    /**
     * How far in from the edge the bend starts, mm; left out, the outside of the part stays at the
     * edge
     */
    setback?: number;
    /** Width along the edge, mm; the rest of the edge when left out */
    width?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Mark a metric thread on a shaft. A mark, as a tapped hole has: the shaft keeps its plain
   * cylinder, and drawings and STEP files state the thread. The shaft is as thick as the nominal
   * diameter, or down to the pitch diameter. Give `feature` to change a saved thread.
   */
  thread(input: {
    /** Tolerance class; leave out for 6g */
    class?: string;
    /**
     * The round edge the thread starts at, by name, where the shaft meets its end or a chamfer. An
     * edit may leave it out
     */
    edge?: string;
    /** The name of a thread to change; leave out to add one */
    feature?: string;
    /** Thread length from the edge, mm; leave out to thread the whole shaft */
    length?: number;
    /** Pitch, mm; leave out for the coarse pitch, such as 1 for M8x1 fine */
    pitch?: number;
    /** ISO metric nominal diameter, mm: 8 for M8, from M1.6 to M64 */
    size: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Set where the mould parts, with the part's draft and wall. A part has one; the command changes
   * it when it is there. Its normal is the pull. Sketches can lie on it, and a formula can read
   * its draft as PartingPlane1.Draft, which a wall's taper follows with `drive`.
   */
  parting_plane(input?: {
    /** The part's draft, degrees; 1 when left out of a new one */
    draft?: number;
    /** Signed distance along that plane's normal, mm */
    offset?: number;
    /**
     * An origin plane, a reference plane's name or a flat face's name; Top when left out of a new
     * one
     */
    plane?: string;
    /** Turns the plane about its own horizontal axis, degrees */
    tilt_x?: number;
    /** Then turns it about its own vertical axis, degrees */
    tilt_y?: number;
    /** The part's wall thickness, mm; 2 when left out of a new one */
    wall?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Stiffen the part with a thin drafted wall. It needs a `parting_plane`. It narrows by the draft
   * as it rises.
   */
  rib(input?: {
    /** Its own draft, degrees; leave out to take the part's */
    draft?: number;
    /**
     * into_walls, the default: it runs on into the first wall each way. as_drawn: it stops where
     * it is drawn
     */
    ends?: "into_walls" | "as_drawn";
    /** The name of a rib to change; leave out to add one */
    feature?: string;
    /** On the parting plane: true rises against the plane's normal, false along it */
    flip?: boolean;
    /**
     * One end of the rib's centre line: [x, y, z] in world coordinates, mm, on the sketch plane;
     * or [u, v] in the plane's own, which stay with it when it moves
     */
    from?: number[];
    /** How high it rises, mm */
    height?: number;
    /** true goes back to the part's draft */
    part_draft?: boolean;
    /**
     * Where it stands: a flat face's name, square to the pull, or `parting` for the parting plane.
     * It rises away from there. An edit may leave it out
     */
    start?: string;
    /** Thickness at its foot in mm, instead of a percentage */
    thickness?: number;
    /**
     * The other end: [x, y, z] in world coordinates, mm, on the sketch plane; or [u, v] in the
     * plane's own, which stay with it when it moves
     */
    to?: number[];
    /** Thickness at its foot as a percentage of the wall; 60 when left out */
    wall_percent?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Add drafted posts, with or without a screw hole. They need a `parting_plane`. They narrow by
   * the draft as they rise, and their holes going in.
   */
  boss(input?: {
    /** Diameter at the foot, mm */
    diameter?: number;
    /** Its own draft, degrees; leave out to take the part's */
    draft?: number;
    /** The name of bosses to change; leave out to add one */
    feature?: string;
    /** On the parting plane: true rises against the plane's normal, false along it */
    flip?: boolean;
    /** Height, mm */
    height?: number;
    /** Depth of the hole from the top, mm */
    hole_depth?: number;
    /** Diameter of the hole in each at its top, mm */
    hole_diameter?: number;
    /** true goes back to the part's draft */
    part_draft?: boolean;
    /** true takes the hole out */
    plain?: boolean;
    /** The bosses' centres */
    points?: number[][];
    /**
     * Where it stands: a flat face's name, square to the pull, or `parting` for the parting plane.
     * It rises away from there. An edit may leave it out
     */
    start?: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Add a raised edge that locates another part, or its groove. It needs a `parting_plane`. It
   * follows the face's outline inside, with sharp corners where the outline has them, and goes
   * round the holes in its way.
   */
  lip(input?: {
    /** Gap to the other part, mm; 0.1 when left out */
    clearance?: number;
    /** Its own draft, degrees; leave out to take the part's */
    draft?: number;
    /** The name of a lip to change; leave out to add one */
    feature?: string;
    /** true cuts the groove for a lip of these sizes */
    groove?: boolean;
    /** Height, mm */
    height?: number;
    /**
     * From the outline in to the lip's outer side, mm; left out, the wall and the clearance, so it
     * sits just inside the other part's wall
     */
    inset?: number;
    /** true goes back to the part's draft */
    part_draft?: boolean;
    /** The flat face whose outline it follows, by name. An edit may leave it out */
    start?: string;
    /** true goes back to the inset the wall and the clearance give */
    wall_inset?: boolean;
    /** Width at its foot, mm */
    width?: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Add snap hooks, or the windows they catch in. They need a `parting_plane`. `feature` answers
   * how far the plastic stretches as strain_percent; compare it with what the plastic allows. The
   * same places and sizes with `window` on the other part cut its windows.
   */
  snap_hook(input?: {
    /** How far the catch stands out, mm */
    catch?: number;
    /** Gap a window leaves round it, mm; 0.1 when left out */
    clearance?: number;
    /** Its own draft, degrees; leave out to take the part's */
    draft?: number;
    /** The name of snap hooks to change; leave out to add one */
    feature?: string;
    /** On the parting plane: true rises against the plane's normal, false along it */
    flip?: boolean;
    /** Slope that bends it on the way in, degrees from the pull; 30 when left out */
    lead_in?: number;
    /** From its foot to the catch, mm */
    length?: number;
    /** true goes back to the part's draft */
    part_draft?: boolean;
    /** One entry for each hook */
    places?: Array<{
      /** The way the catch points, degrees from the plane's horizontal axis */
      angle?: number;
      /**
       * The middle of the hook's foot: [x, y, z] in world coordinates, mm, on the sketch plane; or
       * [u, v] in the plane's own, which stay with it when it moves
       */
      point: number[];
    }>;
    /**
     * Where it stands: a flat face's name, square to the pull, or `parting` for the parting plane.
     * It rises away from there. An edit may leave it out
     */
    start?: string;
    /** Thickness the way it bends, mm */
    thickness?: number;
    /** Width across the hook, mm */
    width?: number;
    /** true cuts the windows for hooks of these sizes in the other part's wall */
    window?: boolean;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Give the part or one body a material. The material comes from the material library and gives
   * the mass its density.
   */
  set_material(input: {
    /** A body's name; without it the material is the whole part's */
    body?: string;
    /** Density in kg/m³, for a material the library does not have; without it the library's */
    density_kg_m3?: number;
    /** A material library's name or id, such as steel-aisi-4140, or any name with density_kg_m3 */
    material: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Rename the selected feature. References to the feature's faces keep working. */
  rename(input: {
    /** The feature's tree name, such as Fillet1 */
    feature: string;
    /** The new tree name, not empty and not used by another feature */
    name: string;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** Change a dimension of a sketch. The sketch solves again and everything after it rebuilds. */
  edit_dimension(input: {
    /** The dimension's number, from 1, as `feature` lists the sketch's dimensions */
    dimension: number;
    /** The sketch's tree name */
    sketch: string;
    /** The new value: mm for lengths, a diameter or radius as the dimension is, degrees for angles */
    value: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /**
   * Grade a lattice's density or a gyroid's level along a part axis. A lattice's beam radius in
   * millimetres, which controls density, or a gyroid's dimensionless network level, not a
   * thickness, is start at part coordinate from on the axis and end at to, linear between and held
   * beyond them. The anchors stay put when the part's size changes. edit_lattice radius or
   * edit_gyroid level makes it one value again.
   */
  grade_field(input: {
    /** The part axis it changes along */
    axis: "x" | "y" | "z";
    /** The value at to and beyond it: beam radius in millimetres, or the dimensionless level */
    end: number;
    /** The lattice or gyroid's tree name, such as Lattice1 */
    feature: string;
    /** Part coordinate on the axis where the value is start, in millimetres */
    from: number;
    /** The value at from and before it: beam radius in millimetres, or the dimensionless level */
    start: number;
    /** Part coordinate on the axis where the value is end, in millimetres; not from */
    to: number;
  }): {
    /** The feature it made or changed; null when it was neither */
    feature: string | null;
    /** Every feature it made */
    made: string[];
  };

  /** The part as it is now. */
  model_summary(): {
    /** Every feature in tree order */
    features: Array<{
      /** Its name in the tree */
      name: string;
      /** ok, or what stops it */
      status: string;
      /** What it is, such as extrude */
      type?: string;
      [more: string]: any;
    }>;
    /** The part's name */
    part: string;
    [more: string]: any;
  };

  /**
   * One feature in detail. Its parameters, the faces it made (surface type, area, centroid, and
   * for planar faces the outward normal and the sketch frame) and the edges it made (length,
   * midpoint, the two faces it joins, and whether it is a convex outside edge or a concave inside
   * corner). Entities are named as the interface names them: a feature by its tree name
   * (Boss-Extrude1), a face or edge as `<feature> · <label>` (Boss-Extrude1 · End cap,
   * Boss-Extrude1 · Edge 3), a vertex as `<feature> · Vertex <n>`.
   */
  feature(input: {
    /** The feature's tree name, such as Boss-Extrude1 */
    name: string;
  }): {
    /** The edges it made */
    edges: Array<{
      /** The faces it joins */
      faces: string[];
      /** Its length */
      length_mm: number;
      /** Its middle [x, y, z] */
      midpoint: number[];
      /** Its name, for a command that takes an edge */
      name: string;
      [more: string]: any;
    }>;
    /** The faces it made */
    faces: Array<{
      /** Its area; null for a lattice or gyroid */
      area_mm2: number | null;
      /** Its centre [x, y, z]; null for a lattice or gyroid */
      centroid: number[] | null;
      /** Its name, for a command that takes a face */
      name: string;
      /** Its type */
      surface: "plane" | "cylinder" | "cone" | "sphere" | "torus" | "spline" | "other" | "field display region";
      [more: string]: any;
    }>;
    /** Its name in the tree */
    name: string;
    /** ok, or what stops it */
    status: string;
    /** What it is, such as extrude */
    type?: string;
    [more: string]: any;
  };

  /**
   * Unfold the sheet metal part as it is now. Returns the size, the outline, the holes and every
   * bend line with its direction, angle and radius, in millimetres from the pattern's lower left
   * corner, seen from the base flange's upper side. Changes nothing.
   */
  flat_pattern(): {
    /** Every bend line */
    bends: Array<{
      /** The flat length the bend takes, mm */
      allowance: number;
      /** degrees */
      angle: number;
      /** Which way it folds */
      direction: "up" | "down";
      /** The flange that made it */
      feature: string | null;
      /** Where its line starts, [x, y] */
      from: number[];
      /** The inside radius, mm */
      radius: number;
      /** Where its line ends, [x, y] */
      to: number[];
    }>;
    /** Every hole */
    holes: Array<Array<{
      /** Which curve it is */
      type: "line" | "arc" | "circle" | "spline";
      [more: string]: any;
    }>>;
    /** The outline, one closed chain */
    outline: Array<{
      /** Which curve it is */
      type: "line" | "arc" | "circle" | "spline";
      [more: string]: any;
    }>;
    /** Its size across and up */
    size: number[];
    /** mm */
    thickness: number;
  };

  /**
   * Show which faces have enough draft. Needs a `parting_plane`, whose normal is the pull. Lists
   * every face that leans from it by less than the angle, and the catches of snap hooks, which
   * need a slide or a window in the mould. A face at the angle passes. Changes nothing. It does
   * not check which way a face leans, nor look for places the mould cannot reach.
   */
  draft_check(input?: {
    /** The least draft to accept, degrees; the part's own when left out */
    angle?: number;
  }): {
    /** The least draft accepted, degrees */
    angle: number;
    /** The faces without enough, and the catches of snap hooks */
    listed: Array<{
      /** The least it leans from the pull anywhere, degrees */
      angle: number;
      /** The angle is read from the display */
      estimated: boolean;
      /** Its name */
      face: string;
      /** Why it is listed */
      why: string;
    }>;
    /** How many of them have it */
    passed: number;
    /** The way the mould opens, [x, y, z] */
    pull: number[];
    /** How many faces need draft: all but those square to the pull */
    sloped_faces: number;
    /** The result in a line */
    summary: string;
  };

  /**
   * Measure one edge length, face area or straight-edge midpoint. Returns exact or bounded
   * evidence on the current geometry without changing the part. quantity midpoint gives a straight
   * edge's midpoint, one enclosure per coordinate.
   */
  measure_entity(input: {
    /** An edge or face interface name; `part` with quantity draft checks every face */
    entity: string;
    /**
     * midpoint: the midpoint coordinates of a straight edge. draft: how far a face leans from the
     * parting plane's pull, or for `part` which faces have less than the part's draft
     */
    quantity?: "midpoint" | "draft";
  }): Record<string, any>;

  /**
   * Click a face, edge or corner for its size, or two for the distance and angle between them.
   * Reads one scalar between two entities of the part, in the part frame, with its bounds and
   * certainty, without changing the part. minimum_distance (the default) is the shortest distance
   * between any two faces or edges; point_distance joins two straight edges' midpoints (a_point
   * and b_point: midpoint); direction_angle is the acute angle between two things with a
   * direction: a straight edge, a circle's or flat face's normal, a cylinder's or cone's axis.
   * distance_mm repeats a minimum distance and gap_mm a face gap. Entities are named as the
   * interface names them: a feature by its tree name (Boss-Extrude1), a face or edge as `<feature>
   * · <label>` (Boss-Extrude1 · End cap, Boss-Extrude1 · Edge 3), a vertex as `<feature> ·
   * Vertex <n>`.
   */
  measure(input: {
    /** First edge or face interface name */
    a: string;
    /** The midpoint of edge a; point_distance needs both */
    a_point?: "midpoint";
    /** Second edge or face interface name */
    b: string;
    /** The midpoint of edge b; point_distance needs both */
    b_point?: "midpoint";
    /** The scalar to read; minimum_distance by default */
    quantity?: "minimum_distance" | "point_distance" | "direction_angle";
  }): Record<string, any>;
}
