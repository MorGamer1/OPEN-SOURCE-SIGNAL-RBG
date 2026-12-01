// Bouncing ball: no sound, just geometry and time. A glowing ball bounces round the canvas
// and leaves a fading trail.
//
// @param speed "Speed" number 1 10 4
// @param trail "Trail length" number 0 95 80

// A value that goes up and down between 0 and `size` as `t` grows.
fn bounce(t, size) {
    let u = t % (2.0 * size);
    if u > size { 2.0 * size - u } else { u }
}

fn draw(g, f) {
    g.fade(f.param("trail") / 100.0);

    let t = f.time * f.param("speed") * 30.0;
    let x = 20.0 + bounce(t, f.width - 40.0);
    let y = 20.0 + bounce(t * 0.6, f.height - 40.0);

    g.glow(x, y, 45, hsv(f.time * 40, 1.0, 1.0));
    g.circle(x, y, 7, rgb(255, 255, 255));
}
