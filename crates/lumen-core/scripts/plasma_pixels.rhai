// Plasma, written per LED: pixel() is asked for the colour of every LED, at its position.
//
// @param scale "Size of the swirls" number 1 100 30
// @param speed "Speed" number 0 10 3

fn pixel(x, y, f) {
    let k = 0.01 + f.param("scale") / 100.0 * 0.06;
    let t = f.time * f.param("speed") * 0.5;

    let v = sin(x * k + t) + sin(y * k * 1.7 - t * 1.3) + sin((x + y) * k * 0.6 + t * 0.7);

    // v runs from -3 to 3. Turn it into a hue, and let it pulse in brightness.
    hsv(v * 60.0 + t * 20.0, 1.0, 0.65 + 0.35 * sin(v * 2.0))
}
