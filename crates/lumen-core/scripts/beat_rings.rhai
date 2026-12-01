// Beat rings: a ring spreads out from a random spot on every beat, and fades.
//
// @param hue "Colour" hue 300
// @param size "Speed of the ring" number 20 400 160

fn draw(g, f) {
    g.fade(0.85);

    // On a beat, remember when and where it happened.
    if f.beat > 0.95 {
        f.remember("when", f.time);
        f.remember("x", random_range(40, 280));
        f.remember("y", random_range(30, 170));
    }

    let age = f.time - f.recall("when", -10.0);
    if age < 1.5 {
        let strength = 1.0 - age / 1.5;
        let colour = hsv(f.param("hue"), 1.0, 1.0).alpha(strength);
        g.ring(f.recall("x", 160.0), f.recall("y", 100.0), age * f.param("size"), 5, colour);
    }

    // A faint glow in the middle that follows the bass.
    g.glow(f.width / 2, f.height / 2, 30 + f.bass * 80, hsv(f.param("hue") + 40, 1.0, 1.0).alpha(f.bass * 0.6));
}
