// Radar sweep: a green line turns round the middle of the canvas, with rings behind it.
// Written per LED, using the angle and the distance from the middle.
//
// @param speed "Turns per minute" number 5 120 30
// @param hue "Colour" hue 130

fn pixel(x, y, f) {
    let cx = f.width / 2.0;
    let cy = f.height / 2.0;

    // The angle of this LED round the middle, 0 to a full turn.
    let angle = atan2(y - cy, x - cx);
    if angle < 0.0 { angle += TAU(); }

    // How far behind the sweeping line this LED is, 0 to a full turn.
    let line = (f.time * f.param("speed") / 60.0 * TAU()) % TAU();
    let behind = (line - angle + TAU()) % TAU();

    let glow = max(0.0, 1.0 - behind / 1.6);
    let rings = if dist(x, y, cx, cy) % 40.0 < 2.0 { 0.18 } else { 0.0 };

    hsv(f.param("hue"), 1.0, min(1.0, glow * glow + rings))
}
