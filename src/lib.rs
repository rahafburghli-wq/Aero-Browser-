mod storage;
mod url_input;

use egui::{Context, Key, TopBottomPanel};
use embedder_traits::EventLoopWaker;
use servo::{
    InputEvent, Modifiers, MouseButton as ServoMouseButton, MouseButtonAction, MouseButtonEvent,
    MouseMoveEvent, RenderingContext, Servo, ServoBuilder, TouchEvent, TouchEventType, TouchId,
    TouchPointerType, WebView, WebViewBuilder, WebViewPoint, WheelDelta, WheelEvent, WheelMode,
    WindowRenderingContext,
};
use std::{cell::RefCell, path::PathBuf, rc::Rc};
use tracing::warn;
use url::Url;
use webrender_api::units::DevicePoint;
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalPosition,
    event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy},
    raw_window_handle::{HasDisplayHandle, HasWindowHandle},
    window::Window,
};

use crate::storage::BrowserStore;

const HOME_URL: &str = "https://duckduckgo.com/";
const TOOLBAR_HEIGHT: f32 = 102.0;

#[derive(Clone)]
struct ServoWaker(EventLoopProxy<WakerEvent>);

#[derive(Debug)]
struct WakerEvent;

impl EventLoopWaker for ServoWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        if let Err(error) = self.0.send_event(WakerEvent) {
            warn!(?error, "Aero could not wake the event loop");
        }
    }
}

struct SharedBrowser {
    window: Window,
    servo: Servo,
    rendering_context: Rc<WindowRenderingContext>,
    webviews: RefCell<Vec<WebView>>,
}

impl servo::WebViewDelegate for SharedBrowser {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.window.request_redraw();
    }
}

struct AeroApp {
    browser: Option<BrowserWindow>,
    data_dir: PathBuf,
    event_loop_proxy: EventLoopProxy<WakerEvent>,
}

struct BrowserWindow {
    shared: Rc<SharedBrowser>,
    egui_context: Context,
    egui_state: egui_winit::State,
    egui_painter: egui_glow::Painter,
    store: BrowserStore,
    address: String,
    active_tab: usize,
    pointer_position: PhysicalPosition<f64>,
    show_bookmarks: bool,
    show_history: bool,
    show_tabs: bool,
}

impl AeroApp {
    fn new(data_dir: PathBuf, event_loop_proxy: EventLoopProxy<WakerEvent>) -> Self {
        Self {
            browser: None,
            data_dir,
            event_loop_proxy,
        }
    }
}

impl ApplicationHandler<WakerEvent> for AeroApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.browser.is_some() {
            return;
        }

        let display_handle = match event_loop.display_handle() {
            Ok(handle) => handle,
            Err(error) => {
                warn!(?error, "Aero could not get the display handle");
                return;
            }
        };

        let window = match event_loop.create_window(
            Window::default_attributes()
                .with_title("Aero Browser")
                .with_transparent(false),
        ) {
            Ok(window) => window,
            Err(error) => {
                warn!(?error, "Aero could not create its window");
                return;
            }
        };

        let window_handle = match window.window_handle() {
            Ok(handle) => handle,
            Err(error) => {
                warn!(?error, "Aero could not get the window handle");
                return;
            }
        };

        let rendering_context =
            match WindowRenderingContext::new(display_handle, window_handle, window.inner_size()) {
                Ok(context) => Rc::new(context),
                Err(error) => {
                    warn!(?error, "Aero could not create Servo's rendering context");
                    return;
                }
            };

        if let Err(error) = rendering_context.make_current() {
            warn!(?error, "Aero could not activate the rendering context");
            return;
        }

        rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .expect("Aero could not install the Rustls AWS-LC crypto provider");

        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(ServoWaker(self.event_loop_proxy.clone())))
            .build();
        servo.setup_logging();

        let shared = Rc::new(SharedBrowser {
            window,
            servo,
            rendering_context,
            webviews: RefCell::new(Vec::new()),
        });

        let initial_url = Url::parse(HOME_URL).expect("Aero's home URL is valid");
        let initial_webview = WebViewBuilder::new(&shared.servo, shared.rendering_context.clone())
            .url(initial_url.clone())
            .hidpi_scale_factor(euclid::Scale::new(shared.window.scale_factor() as f32))
            .delegate(shared.clone())
            .build();

        shared.webviews.borrow_mut().push(initial_webview);

        let egui_context = Context::default();
        let egui_state = egui_winit::State::new(
            egui_context.clone(),
            egui::ViewportId::ROOT,
            &shared.window,
            Some(shared.window.scale_factor() as f32),
            None,
            None,
        );

        let egui_painter = match egui_glow::Painter::new(
            shared.rendering_context.glow_gl_api(),
            "",
            None,
            false,
        ) {
            Ok(painter) => painter,
            Err(error) => {
                warn!(?error, "Aero could not create its Rust UI painter");
                return;
            }
        };

        let mut store = BrowserStore::load(&self.data_dir);
        store.add_visit("DuckDuckGo".to_owned(), initial_url.to_string());

        self.browser = Some(BrowserWindow {
            shared,
            egui_context,
            egui_state,
            egui_painter,
            store,
            address: initial_url.to_string(),
            active_tab: 0,
            pointer_position: PhysicalPosition::new(0.0, 0.0),
            show_bookmarks: false,
            show_history: false,
            show_tabs: false,
        });
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: WakerEvent) {
        if let Some(browser) = self.browser.as_mut() {
            browser.shared.servo.spin_event_loop();
            browser.shared.window.request_redraw();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        let Some(browser) = self.browser.as_mut() else {
            return;
        };

        let response = browser
            .egui_state
            .on_window_event(&browser.shared.window, &event);

        if response.repaint {
            browser.shared.window.request_redraw();
        }

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => browser.redraw(),
            WindowEvent::Resized(size) => {
                browser.shared.rendering_context.resize(size);
                if let Some(webview) = browser.active_webview() {
                    webview.resize(size);
                }
                browser.shared.window.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                browser.pointer_position = position;
                if !response.consumed {
                    browser.forward_mouse_move(position);
                }
            }
            WindowEvent::MouseInput { state, button, .. } if !response.consumed => {
                browser.forward_mouse_button(state, button);
            }
            WindowEvent::Touch(touch) if !response.consumed => {
                browser.forward_touch(touch.phase, touch.id, touch.location);
            }
            WindowEvent::MouseWheel { delta, .. } if !response.consumed => {
                browser.forward_wheel(delta);
            }
            _ => {}
        }

        browser.shared.servo.spin_event_loop();
    }
}

impl BrowserWindow {
    fn active_webview(&self) -> Option<WebView> {
        self.shared.webviews.borrow().get(self.active_tab).cloned()
    }

    fn navigate(&mut self, value: &str) {
        match url_input::resolve_address(value) {
            Ok(url) => {
                if let Some(webview) = self.active_webview() {
                    webview.load(url.clone());
                    self.address = url.to_string();
                    self.store.add_visit(
                        url.host_str().unwrap_or("Website").to_owned(),
                        url.to_string(),
                    );
                    self.shared.servo.spin_event_loop();
                    self.shared.window.request_redraw();
                }
            }
            Err(error) => warn!(?error, "Aero rejected an invalid address"),
        }
    }

    fn new_tab(&mut self, url: Url) {
        if let Some(previous) = self.active_webview() {
            previous.hide();
        }

        let webview =
            WebViewBuilder::new(&self.shared.servo, self.shared.rendering_context.clone())
                .url(url.clone())
                .hidpi_scale_factor(euclid::Scale::new(self.shared.window.scale_factor() as f32))
                .delegate(self.shared.clone())
                .build();

        self.shared.webviews.borrow_mut().push(webview);
        self.active_tab = self.shared.webviews.borrow().len() - 1;
        self.address = url.to_string();
        if let Some(active) = self.active_webview() {
            active.show();
        }
        self.store.add_visit(
            url.host_str().unwrap_or("Website").to_owned(),
            url.to_string(),
        );
        self.shared.window.request_redraw();
    }

    fn switch_tab(&mut self, index: usize) {
        let count = self.shared.webviews.borrow().len();
        if index >= count || index == self.active_tab {
            return;
        }

        if let Some(previous) = self.active_webview() {
            previous.hide();
        }
        self.active_tab = index;
        if let Some(active) = self.active_webview() {
            active.show();
            self.address = active
                .url()
                .map(|url| url.to_string())
                .unwrap_or_else(|| HOME_URL.to_owned());
        }
        self.shared.window.request_redraw();
    }

    fn redraw(&mut self) {
        if self.shared.rendering_context.make_current().is_err() {
            return;
        }

        self.shared.servo.spin_event_loop();
        if let Some(webview) = self.active_webview() {
            webview.paint();
            if let Some(url) = webview.url() {
                self.address = url.to_string();
            }
        }

        let window = &self.shared.window;
        let raw_input = self.egui_state.take_egui_input(window);

        let bookmarks = self.store.bookmarks.clone();
        let history = self.store.history.clone();
        let tabs: Vec<(usize, String)> = self
            .shared
            .webviews
            .borrow()
            .iter()
            .enumerate()
            .map(|(index, webview)| {
                let title = webview
                    .page_title()
                    .or_else(|| {
                        webview
                            .url()
                            .and_then(|url| url.host_str().map(str::to_owned))
                    })
                    .unwrap_or_else(|| "New tab".to_owned());
                (index, title)
            })
            .collect();

        let tab_count = tabs.len();
        let current_url = self.address.clone();
        let mut address = self.address.clone();
        let mut navigate_to: Option<String> = None;
        let mut go_back = false;
        let mut go_forward = false;
        let mut reload = false;
        let mut add_tab = false;
        let mut add_bookmark = false;
        let mut selected_tab = None;
        let mut show_bookmarks = self.show_bookmarks;
        let mut show_history = self.show_history;
        let mut show_tabs = self.show_tabs;

        self.egui_context.set_visuals(aero_visuals());
        let mut output = self.egui_context.run(raw_input, |ctx| {
            TopBottomPanel::top("aero_toolbar")
                .exact_height(TOOLBAR_HEIGHT)
                .show(ctx, |ui| {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.add_sized([36.0, 36.0], egui::Button::new("←")).clicked() {
                            go_back = true;
                        }
                        if ui.add_sized([36.0, 36.0], egui::Button::new("→")).clicked() {
                            go_forward = true;
                        }
                        if ui.add_sized([36.0, 36.0], egui::Button::new("↻")).clicked() {
                            reload = true;
                        }
                        if ui
                            .add_sized([36.0, 36.0], egui::Button::new("＋"))
                            .clicked()
                        {
                            add_tab = true;
                        }
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("AERO")
                                .strong()
                                .color(egui::Color32::from_rgb(142, 184, 255)),
                        );
                    });

                    ui.add_space(7.0);
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 58.0).max(120.0);
                        let response = ui.add_sized(
                            [width, 38.0],
                            egui::TextEdit::singleline(&mut address)
                                .hint_text("Search or enter address")
                                .desired_width(width),
                        );
                        let enter_pressed = response.lost_focus()
                            && ui.input(|input| input.key_pressed(Key::Enter));
                        if enter_pressed || ui.button("Go").clicked() {
                            navigate_to = Some(address.clone());
                        }
                    });
                });

            TopBottomPanel::bottom("aero_bottom_bar")
                .exact_height(46.0)
                .show(ctx, |ui| {
                    ui.horizontal_centered(|ui| {
                        if ui.button("Bookmarks").clicked() {
                            show_bookmarks = !show_bookmarks;
                        }
                        if ui.button("History").clicked() {
                            show_history = !show_history;
                        }
                        if ui.button(format!("{tab_count} tabs")).clicked() {
                            show_tabs = !show_tabs;
                        }
                        if ui.button("☆ Save").clicked() {
                            add_bookmark = true;
                        }
                    });
                });

            if show_bookmarks {
                let mut close_bookmarks = false;
                egui::Window::new("Bookmarks")
                    .open(&mut show_bookmarks)
                    .resizable(false)
                    .show(ctx, |ui| {
                        if bookmarks.is_empty() {
                            ui.label("Your saved pages will appear here.");
                        }
                        for bookmark in &bookmarks {
                            if ui.button(&bookmark.title).clicked() {
                                navigate_to = Some(bookmark.url.clone());
                                close_bookmarks = true;
                            }
                        }
                    });
                if close_bookmarks {
                    show_bookmarks = false;
                }
            }

            if show_history {
                let mut close_history = false;
                egui::Window::new("History")
                    .open(&mut show_history)
                    .resizable(false)
                    .show(ctx, |ui| {
                        if history.is_empty() {
                            ui.label("Pages you visit will appear here.");
                        }
                        for entry in history.iter().take(30) {
                            if ui.button(&entry.title).clicked() {
                                navigate_to = Some(entry.url.clone());
                                close_history = true;
                            }
                        }
                    });
                if close_history {
                    show_history = false;
                }
            }

            if show_tabs {
                let mut close_tabs = false;
                egui::Window::new("Tabs")
                    .open(&mut show_tabs)
                    .resizable(false)
                    .show(ctx, |ui| {
                        for (index, title) in &tabs {
                            if ui.button(title).clicked() {
                                selected_tab = Some(*index);
                                close_tabs = true;
                            }
                        }
                    });
                if close_tabs {
                    show_tabs = false;
                }
            }
        });

        self.egui_state
            .handle_platform_output(window, output.platform_output);

        let primitives = self
            .egui_context
            .tessellate(output.shapes, output.pixels_per_point);
        let size = window.inner_size();
        self.egui_painter.paint_and_update_textures(
            [size.width, size.height],
            output.pixels_per_point,
            &primitives,
            &mut output.textures_delta,
        );

        self.shared.rendering_context.present();

        self.address = address;
        self.show_bookmarks = show_bookmarks;
        self.show_history = show_history;
        self.show_tabs = show_tabs;

        if let Some(url) = navigate_to {
            self.navigate(&url);
        }
        if let Some(index) = selected_tab {
            self.switch_tab(index);
        }
        if add_tab {
            self.new_tab(Url::parse(HOME_URL).expect("valid home URL"));
        }
        if add_bookmark {
            if let Some(webview) = self.active_webview() {
                if let Some(url) = webview.url() {
                    let title = webview
                        .page_title()
                        .unwrap_or_else(|| url.host_str().unwrap_or("Saved page").to_owned());
                    self.store.add_bookmark(title, url.to_string());
                }
            }
        }
        if go_back {
            if let Some(webview) = self.active_webview() {
                if webview.can_go_back() {
                    webview.go_back(1);
                }
            }
        }
        if go_forward {
            if let Some(webview) = self.active_webview() {
                if webview.can_go_forward() {
                    webview.go_forward(1);
                }
            }
        }
        if reload {
            if let Some(webview) = self.active_webview() {
                webview.reload();
            }
        }
        if current_url != self.address {
            self.shared.window.request_redraw();
        }
    }

    fn forward_mouse_move(&self, position: PhysicalPosition<f64>) {
        if let Some(webview) = self.active_webview() {
            let point =
                WebViewPoint::Device(DevicePoint::new(position.x as f32, position.y as f32));
            webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point)));
        }
    }

    fn forward_mouse_button(&self, state: ElementState, button: MouseButton) {
        let servo_button = match button {
            MouseButton::Left => ServoMouseButton::Primary,
            MouseButton::Middle => ServoMouseButton::Auxiliary,
            MouseButton::Right => ServoMouseButton::Secondary,
            MouseButton::Back => ServoMouseButton::Back,
            MouseButton::Forward => ServoMouseButton::Forward,
            MouseButton::Other(value) => ServoMouseButton::Other(value),
        };
        let action = match state {
            ElementState::Pressed => MouseButtonAction::Down,
            ElementState::Released => MouseButtonAction::Up,
        };

        if let Some(webview) = self.active_webview() {
            let point = WebViewPoint::Device(DevicePoint::new(
                self.pointer_position.x as f32,
                self.pointer_position.y as f32,
            ));
            webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
                action,
                servo_button,
                point,
            )));
        }
    }

    fn forward_touch(&self, phase: TouchPhase, id: u64, position: PhysicalPosition<f64>) {
        let event_type = match phase {
            TouchPhase::Started => TouchEventType::Down,
            TouchPhase::Moved => TouchEventType::Move,
            TouchPhase::Ended => TouchEventType::Up,
            TouchPhase::Cancelled => TouchEventType::Cancel,
        };

        if let Some(webview) = self.active_webview() {
            let point =
                WebViewPoint::Device(DevicePoint::new(position.x as f32, position.y as f32));
            webview.notify_input_event(InputEvent::Touch(TouchEvent::new(
                event_type,
                TouchId(id as i32),
                point,
                TouchPointerType::Touch,
            )));
        }
    }

    fn forward_wheel(&self, delta: MouseScrollDelta) {
        let (x, y, mode) = match delta {
            MouseScrollDelta::LineDelta(x, y) => {
                (x as f64 * 76.0, y as f64 * 76.0, WheelMode::DeltaLine)
            }
            MouseScrollDelta::PixelDelta(position) => {
                (position.x, position.y, WheelMode::DeltaPixel)
            }
        };

        if let Some(webview) = self.active_webview() {
            let point = WebViewPoint::Device(DevicePoint::new(
                self.pointer_position.x as f32,
                self.pointer_position.y as f32,
            ));
            webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
                WheelDelta { x, y, z: 0.0, mode },
                point,
                Modifiers::default(),
            )));
        }
    }
}

fn aero_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = egui::Color32::from_rgb(13, 20, 34);
    visuals.window_fill = egui::Color32::from_rgb(20, 29, 46);
    visuals.extreme_bg_color = egui::Color32::from_rgb(8, 13, 23);
    visuals.faint_bg_color = egui::Color32::from_rgb(34, 46, 66);
    visuals.override_text_color = Some(egui::Color32::from_rgb(236, 242, 252));
    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(29, 43, 66);
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(48, 70, 105);
    visuals.widgets.active.bg_fill = egui::Color32::from_rgb(58, 105, 168);
    visuals
}

fn launch(event_loop: EventLoop<WakerEvent>, data_dir: PathBuf) {
    // EventLoopProxy is created before run_app; ActiveEventLoop does not expose
    // create_proxy() while handling the resumed callback.
    let event_loop_proxy = event_loop.create_proxy();
    let mut app = AeroApp::new(data_dir, event_loop_proxy);
    if let Err(error) = event_loop.run_app(&mut app) {
        warn!(?error, "Aero event loop stopped with an error");
    }
}

/// Desktop entry point used for development and UI testing.
#[cfg(not(target_os = "android"))]
pub fn run_desktop() {
    let event_loop = EventLoop::<WakerEvent>::with_user_event()
        .build()
        .expect("Aero could not create an event loop");

    let data_dir = std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".aero");
    launch(event_loop, data_dir);
}

/// Android NativeActivity entry point. No Java or Kotlin Activity source is used.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;

    let data_dir = app
        .internal_data_path()
        .unwrap_or_else(|| std::env::temp_dir().join("aero"));

    let event_loop = EventLoop::<WakerEvent>::with_user_event()
        .with_android_app(app)
        .build()
        .expect("Aero could not create the Android event loop");

    launch(event_loop, data_dir);
}
