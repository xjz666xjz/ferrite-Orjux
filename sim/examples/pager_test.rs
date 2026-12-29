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
    s.app.open(Dest::Pager);
    s.run(80);
    println!("pager: {:?}", s.app.screen());
    s.press(Key::Exit, 80); s.run(80); println!("after dismiss: {:?}", s.app.screen());
    s.app.key_down(Key::Digit(5), s.t, &s.store);
    println!("after down5: screen={:?}", s.app.screen());
    s.t += 80;
    s.app.tick(s.t, &s.radio.live, &s.store);
    println!("after tick5: screen={:?}", s.app.screen());
    s.app.key_up(Key::Digit(5), s.t, &s.store);
    s.run(80);
    println!("after 5: screen={:?}", s.app.screen());
    save(&s.fb, "/tmp/pager_text0.png");
    s.press(Key::Hash, 80);
    s.run(60);
    println!("after #: screen={:?}", s.app.screen());
    for d in [9u8, 4, 2, 6, 4] { s.press(Key::Digit(d), 80); }
    s.run(80);
    println!("after digits: screen={:?}", s.app.screen());
    save(&s.fb, "/tmp/pager_text1.png");
    s.press(Key::Menu, 80);
    s.run(80);
    println!("after OK: screen={:?}", s.app.screen());
    save(&s.fb, "/tmp/pager_text2.png");
    s.press(Key::Menu, 80);
    s.run(80);
    println!("after save: screen={:?} len={} txt={:?}", s.app.screen(), s.app.pager.n, String::from_utf8_lossy(&s.app.pager.text[..s.app.pager.n as usize]));
}
fn save(fb: &FrameBuffer, path: &str) {
    let rgb = fb.rgb();
    let (w, h) = (ferrite_ui::panel::W as u32, ferrite_ui::panel::H as u32);
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.write_header().unwrap().write_image_data(&rgb).unwrap();
}
