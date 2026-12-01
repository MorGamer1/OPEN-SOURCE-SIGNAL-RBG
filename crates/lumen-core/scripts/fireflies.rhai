// Fireflies: soft lights that drift about on smooth noise and pulse. No sound.
//
// @param count "Fireflies" number 1 40 20
// @param hue "Colour" hue 50

fn draw(g, f) {
    g.fade(0.9);
    g.blend("add");

    for i in 0..f.param("count") {
        let x = noise(i * 7.1, f.time * 0.15) * f.width;
        let y = noise(i * 3.3 + 50.0, f.time * 0.15 + 9.0) * f.height;
        let pulse = 0.5 + 0.5 * sin(f.time * 2.0 + i);
        g.glow(x, y, 28, hsv(f.param("hue") + i * 3, 0.8, 1.0).alpha(pulse));
    }
}
