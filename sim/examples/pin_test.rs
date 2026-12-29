use ferrite_app::screens::nav::Dest;
use ferrite_core::keys::Key;
use ferrite_ui::fb::FrameBuffer;

struct S<T: ferrite_app::chan::ChannelStore> {
    app: ferrite_app::App,
    dev: ferrite_core::msg::Device,
    radio: ferrite_sim::fake::FakeRadio,
    store: T,
    t: u32,
    fb: FrameBuffer,
}

impl<T: ferrite_app::chan::ChannelStore> S<T> {
    fn run(&mut self, ms: u32) {
        let end = self.t + ms;
        while self.t <= end {
            while let Some(c) = self.app.pop_cmd() { self.radio.cmd(c); }
            self.radio.step(self.t as f32 / 1000.0, self.app.active());
            self.app.tick(self.t, &self.radio.live, &self.store);
            self.app.render(&mut self.fb, &self.radio.live, &self.dev, &self.store);
            self.t += 20;
        }
    }
    fn press(&mut self, key: Key, hold: u32) {
        self.app.key_down(key, self.t, &self.store);
        self.t += hold;
        self.app.tick(self.t, &self.radio.live, &self.store);
        self.app.key_up(key, self.t, &self.store);
        self.run(40);
    }
}

fn main() {
    let store = ferrite_sim::fake::store();
    let dev = ferrite_sim::fake::device();
    let mut app = ferrite_sim::fake::app();
    app.settings_mut().backlight = 0;
    let mut radio = ferrite_sim::fake::FakeRadio::new();
    ferrite_sim::fake::sample(&mut app, &store, &mut radio);
    let mut s = S { app, dev, radio, store, t: 0, fb: FrameBuffer::new() };
    s.run(500);
    s.app.open(Dest::Text(ferrite_app::screens::text::TextFor::ChannelName));
    s.run(60);
    s.press(Key::Hash, 80);
    for d in [9u8, 4, 2, 6, 4] { s.press(Key::Digit(d), 80); }
    for _ in 0..7 { s.press(Key::Right, 80); }
    println!("before OK: screen={:?}", s.app.screen());
    save(&s.fb, "/tmp/pin_before_ok.png");
    s.press(Key::Menu, 80);
    save(&s.fb, "/tmp/pin_after_ok.png");
    println!("after OK: screen={:?}", s.app.screen());
    s.press(Key::Menu, 80);
    println!("after save: screen={:?} ch={:?}", s.app.screen(), s.app.slot(s.app.active()).ch.map(|c| String::from_utf8_lossy(c.name()).to_string()));
}
fn save(fb: &FrameBuffer, path: &str) {
    let rgb = fb.rgb();
    let (w, h) = (ferrite_ui::panel::W as u32, ferrite_ui::panel::H as u32);
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.write_header().unwrap().write_image_data(&rgb).unwrap();
}
