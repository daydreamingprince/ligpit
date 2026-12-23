/* Where paper may be. A sheet is treated as a ball of its own reach, so no corner of it can touch
   what the ball cannot. The room is three fields: a right-hand limit (window and wall), a depth
   behind which nothing goes (back wall, cabinet, open drawers, lamp), and a height under which
   nothing goes (desk, mug, pad, stamp). A sheet is only ever eased left, toward the eye, or up,
   so it cannot jump from one side of a thing to the other. Nothing here allocates. */

const WALL = -1.75, RIGHT = 3.16;
const soft = (x, floor) => floor + Math.log1p(Math.exp(Math.min((floor - x) * -9, 60))) / 9;
const step = (a, b, x) => { const t = x <= a ? 0 : x >= b ? 1 : (x - a) / (b - a); return t * t * (3 - 2 * t); };
/* 1 within reach of the thing, easing to 0 a little further out */
const near = (dist, reach, fade) => 1 - step(reach, reach + fade, dist);

export function solids(set, stamp) {
  const room = { rows: 1, lamp: 0 }; // lamp: how far the lamp stands from its wide-screen place

  function segment(x, y, ax, ay, bx, by) {
    const dx = bx - ax, dy = by - ay;
    const t = Math.min(1, Math.max(0, ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)));
    return Math.hypot(x - ax - dx * t, y - ay - dy * t);
  }

  let need = WALL;
  function behind(dist, r, front) {
    const w = near(dist, r, .5);
    if (w > 0) need = Math.max(need, WALL + (front - WALL) * w);
  }
  const beside = (x, y, cx, half, top) => Math.hypot(Math.max(Math.abs(x - cx) - half, 0), Math.max(y - top, 0));

  function depth(x, y, r) {
    need = WALL;
    if (room.rows === 1) behind(beside(x, y, 0, 2.6, .72), r, -.89);
    else {
      behind(beside(x, y, 0, 1.33, .7), r, -.31);
      behind(beside(x, y, 0, 1.33, 1.34), r, -.89);
    }
    for (let i = 0; i < 6; i++) {
      const d = set.drawers[i], at = d.group.position;
      behind(beside(x, y, at.x, d.W / 2 + .02, at.y + d.H / 2), r, at.z + d.D / 2 + .1);
    }
    const o = room.lamp;
    behind(Math.hypot(x - 2.34 - o, y - 2.06) - .39, r, -.18);
    behind(segment(x, y, 2.98 + o, .05, 3.2 + o, 1.25) - .07, r, -.76);
    behind(segment(x, y, 3.2 + o, 1.25, 2.5 + o, 2.15) - .07, r, -.55);
    behind(beside(x, y, 2.98 + o, .3, .14), r, -.5);
    const mug = set.mug.position; // passed in front of: lifting over it would carry a sheet up into the words
    behind(beside(x, y, mug.x, .3, .37), r, mug.z + .18);
    return need + r;
  }

  let floor = 0;
  function on(x, z, at, round, top, r) {
    const w = near(Math.hypot(x - at.x, z - at.z) - round, r, .35);
    if (w > 0) floor = Math.max(floor, top * w);
  }
  function height(x, z, r, stamped) {
    floor = .02;
    on(x, z, set.pad.position, .36, .06, r);
    if (stamped && stamp.position.y < .5) on(x, z, stamp.position, .3, .55, r);
    return floor + r;
  }

  /* move pos (a Vector3) into open air for a sheet reaching r from its middle */
  room.keep = (pos, r, stamped = true) => {
    /* round the stamp once it has left its pad */
    if (stamped && stamp.position.y > .15) {
      const dx = pos.x - stamp.position.x, dy = pos.y - stamp.position.y - .25, dz = pos.z - stamp.position.z;
      const d = Math.hypot(dx, dy, dz), min = .4 + r;
      if (d < min + .3 && d > 1e-3) {
        const by = (soft(d, min) - d) / d;
        pos.x += dx * by; pos.y += dy * by; pos.z += dz * by;
      }
    }
    pos.x = -soft(-pos.x, -(RIGHT - r));
    pos.z = soft(pos.z, depth(pos.x, pos.y, r));
    pos.y = soft(pos.y, height(pos.x, pos.z, r, stamped && stamp.position.y <= .15));
  };
  return room;
}
