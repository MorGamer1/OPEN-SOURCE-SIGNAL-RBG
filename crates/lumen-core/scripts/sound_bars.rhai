// Sound bars: one bar for each band of the sound, rising from the bottom.
// Low sounds are on the left and high sounds on the right.
//
// @param sensitivity "Sensitivity" number 1 100 50
// @param hue "Start hue" hue 200
// @param flash "Flash on the beat" bool true

fn draw(g, f) {
    g.clear(rgb(0, 0, 0));

    let bars = 16;
    let w = f.width / bars;
    let gain = 0.25 + f.param("sensitivity") / 100.0 * 3.75;

    for i in 0..bars {
        let h = min(f.band(i) * gain, 1.0) * f.height;
        let colour = hsv(f.param("hue") + i * 10, 1.0, 1.0);
        g.rect(i * w + 1, f.height - h, w - 2, h, colour);
    }

    if f.param("flash") {
        g.blend("add");
        g.glow(f.width / 2, f.height, 160, rgb(255, 255, 255).alpha(f.beat * 0.5));
    }
}
