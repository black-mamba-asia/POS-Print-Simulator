//! Renders a raw ESC/POS file (or the sample) to a PGM image for inspection.
//! cargo run -p escpos --example render_png -- [file.bin] out.pgm
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (data, out) = match args.len() {
        3 => (std::fs::read(&args[1]).expect("read"), args[2].clone()),
        _ => (escpos::sample_receipt(42, "21/12/2026 22:00"), args.get(1).cloned().unwrap_or("out.pgm".into())),
    };
    let doc = escpos::parse(&data, 42);
    let c = escpos::render(&doc, &mut escpos::Rasterizer::new());
    let mut f = format!("P5\n{} {}\n255\n", c.width, c.height).into_bytes();
    f.extend_from_slice(&c.pixels);
    std::fs::write(out, f).unwrap();
    eprintln!("warnings: {:?}", doc.warnings);
}
