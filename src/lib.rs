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

const BLANK_URL: &str = "about:blank";
const TOOLBAR_HEIGHT: f32 = 124.0;
const BOTTOM_BAR_HEIGHT: f32 = 58.0;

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
    show_menu: bool,
    show_settings: bool,
    show_start_page: bool,
    dark_theme: bool,
    page_touches: std::collections::HashSet<u64>,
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

        let initial_url = Url::parse(BLANK_URL).expect("Aero's blank URL is valid");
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

        let store = BrowserStore::load(&self.data_dir);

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
            show_menu: false,
            show_settings: false,
            show_start_page: true,
            dark_theme: true,
            page_touches: std::collections::HashSet::new(),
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
            WindowEvent::Touch(touch) => {
                // egui may claim Android touch events even when no toolbar control
                // was hit. Route touch sequences that begin in the page viewport
                // directly to Servo so links, scrolling, and form controls work.
                let scale = browser.shared.window.scale_factor();
                let height = browser.shared.window.inner_size().height as f64;
                match touch.phase {
                    TouchPhase::Started => {
                        let page_top = TOOLBAR_HEIGHT as f64 * scale;
                        let page_bottom = height - BOTTOM_BAR_HEIGHT as f64 * scale;
                        if touch.location.y >= page_top && touch.location.y <= page_bottom {
                            browser.page_touches.insert(touch.id);
                            browser.forward_touch(touch.phase, touch.id, touch.location);
                        }
                    }
                    TouchPhase::Moved | TouchPhase::Ended | TouchPhase::Cancelled => {
                        if browser.page_touches.contains(&touch.id) {
                            browser.forward_touch(touch.phase, touch.id, touch.location);
                            if matches!(touch.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                                browser.page_touches.remove(&touch.id);
                            }
                        }
                    }
                }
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
                    self.show_start_page = false;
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
        self.address = if url.as_str() == BLANK_URL {
            String::new()
        } else {
            url.to_string()
        };
        self.show_start_page = url.as_str() == BLANK_URL;
        if let Some(active) = self.active_webview() {
            active.show();
        }
        if url.as_str() != BLANK_URL {
            self.store.add_visit(
                url.host_str().unwrap_or("Website").to_owned(),
                url.to_string(),
            );
        }
        self.shared.window.request_redraw();
    }

    fn switch_tab(&mut self, index: usize) {
        let count = self.shared.webviews.borrow().len();
        if index >= count || index == active_tab {
            return;
        }

        if let Some(previous) = self.active_webview() {
            previous.hide();
        }
        self.active_tab = index;
        if let Some(active) = self.active_webview() {
            active.show();
            let active_url = active.url();
            self.show_start_page = active_url
                .as_ref()
                .is_none_or(|url| url.as_str() == BLANK_URL);
            self.address = active_url
                .filter(|url| url.as_str() != BLANK_URL)
                .map(|url| url.to_string())
                .unwrap_or_default();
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
                if url.as_str() == BLANK_URL {
                    self.show_start_page = true;
                    self.address.clear();
                } else {
                    self.show_start_page = false;
                    self.address = url.to_string();
                }
            }
        }

        let window = &self.shared.window;
        let raw_input = self.egui_state.take_egui_input(window);
        let bookmarks = self.store.bookmarks.clone();
        let history = self.store.history.clone();
        let tabs: Vec<(usize, String, bool)> = self
            .shared
            .webviews
            .borrow()
            .iter()
            .enumerate()
            .map(|(index, webview)| {
                let url = webview.url();
                let title = webview
                    .page_title()
                    .or_else(|| {
                        url.as_ref()
                            .and_then(|url| url.host_str().map(str::to_owned))
                    })
                    .unwrap_or_else(|| "New tab".to_owned());
                (
                    index,
                    title,
                    url.as_ref().is_none_or(|url| url.as_str() == BLANK_URL),
                )
            })
            .collect();

        let tab_count = tabs.len();
        let mut address = self.address.clone();
        let mut navigate_to: Option<String> = None;
        let mut go_back = false;
        let mut go_forward = false;
        let mut reload = false;
        let mut add_tab = false;
        let mut go_home = false;
        let mut add_bookmark = false;
        let mut selected_tab = None;
        let mut close_tab = None;
        let mut show_bookmarks = self.show_bookmarks;
        let mut show_history = self.show_history;
        let mut show_tabs = self.show_tabs;
        let mut show_menu = self.show_menu;
        let mut show_settings = self.show_settings;
        let mut dark_theme = self.dark_theme;
        let show_start_page = self.show_start_page;
        let active_tab = self.active_tab;
        let current_host = self
            .active_webview()
            .and_then(|webview| webview.url())
            .and_then(|url| url.host_str().map(str::to_owned));
        let mut remove_bookmark: Option<String> = None;

        self.egui_context.set_visuals(aero_visuals(dark_theme));
        let mut output = self.egui_context.run(raw_input, |ctx| {
            TopBottomPanel::top("aero_toolbar")
                .exact_height(TOOLBAR_HEIGHT)
                .frame(
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(12, 19, 32))
                        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(35, 49, 70)))
                        .inner_margin(egui::Margin::same(8)),
                )
                .show(ctx, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(7.0, 5.0);

                    // Brand row.
                    ui.horizontal(|ui| {
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(54, 119, 220))
                            .corner_radius(egui::CornerRadius::same(10))
                            .inner_margin(egui::Margin::same(5))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new("A")
                                        .size(19.0)
                                        .strong()
                                        .color(egui::Color32::WHITE),
                                );
                            });
                        ui.vertical(|ui| {
                            ui.label(
                                egui::RichText::new("AERO")
                                    .size(17.0)
                                    .strong()
                                    .color(egui::Color32::from_rgb(232, 241, 255)),
                            );
                            ui.label(
                                egui::RichText::new("BROWSER")
                                    .size(8.0)
                                    .strong()
                                    .color(egui::Color32::from_rgb(121, 151, 190)),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_sized([34.0, 31.0], egui::Button::new(
                                    egui::RichText::new("⋮").size(22.0),
                                ))
                                .clicked()
                            {
                                show_menu = !show_menu;
                            }
                            if ui
                                .add_sized([34.0, 31.0], egui::Button::new(
                                    egui::RichText::new("＋").size(20.0),
                                ))
                                .clicked()
                            {
                                add_tab = true;
                            }
                            ui.label(
                                egui::RichText::new(format!("{tab_count}"))
                                    .size(11.0)
                                    .color(egui::Color32::from_rgb(147, 170, 201)),
                            );
                        });
                    });

                    // Address / search field.
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 49.0).max(100.0);
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(25, 37, 56))
                            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(48, 65, 91)))
                            .corner_radius(egui::CornerRadius::same(14))
                            .inner_margin(egui::Margin::same(7))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("⌕")
                                            .size(20.0)
                                            .color(egui::Color32::from_rgb(121, 171, 244)),
                                    );
                                    let response = ui.add_sized(
                                        [width - 39.0, 28.0],
                                        egui::TextEdit::singleline(&mut address)
                                            .frame(false)
                                            .hint_text("Search or enter a website")
                                            .desired_width(width - 39.0),
                                    );
                                    let enter = response.lost_focus()
                                        && ui.input(|input| input.key_pressed(Key::Enter));
                                    if enter {
                                        navigate_to = Some(address.clone());
                                    }
                                });
                            });
                        if ui
                            .add_sized([38.0, 39.0], egui::Button::new(
                                egui::RichText::new("→").size(21.0).strong(),
                            ))
                            .clicked()
                        {
                            navigate_to = Some(address.clone());
                        }
                    });

                    // Navigation controls.
                    ui.horizontal(|ui| {
                        if ui.add_sized([33.0, 25.0], egui::Button::new("‹")).clicked() {
                            go_back = true;
                        }
                        if ui.add_sized([33.0, 25.0], egui::Button::new("›")).clicked() {
                            go_forward = true;
                        }
                        if ui.add_sized([33.0, 25.0], egui::Button::new("↻")).clicked() {
                            reload = true;
                        }
                        if ui.add_sized([33.0, 25.0], egui::Button::new("⌂")).clicked() {
                            go_home = true;
                        }
                        if ui.add_sized([33.0, 25.0], egui::Button::new("☆")).clicked() {
                            add_bookmark = true;
                        }
                        ui.add_space(3.0);
                        if let Some(host) = current_host {
                            ui.label(
                                egui::RichText::new(format!("🔒  {host}"))
                                    .size(10.0)
                                    .color(egui::Color32::from_rgb(129, 164, 211)),
                            );
                        } else {
                            ui.label(
                                egui::RichText::new("Your web, your way")
                                    .size(10.0)
                                    .color(egui::Color32::from_rgb(111, 139, 175)),
                            );
                        }
                    });
                });

            TopBottomPanel::bottom("aero_bottom_bar")
                .exact_height(BOTTOM_BAR_HEIGHT)
                .frame(
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(12, 19, 32))
                        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(35, 49, 70)))
                        .inner_margin(egui::Margin::same(7)),
                )
                .show(ctx, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 12.0) / 4.0;
                        if ui.add_sized([width, 40.0], egui::Button::new("⌂\nHome")).clicked() {
                            go_home = true;
                        }
                        if ui.add_sized([width, 40.0], egui::Button::new("☆\nSaved")).clicked() {
                            show_bookmarks = !show_bookmarks;
                            show_history = false;
                            show_tabs = false;
                        }
                        if ui.add_sized([width, 40.0], egui::Button::new(format!("▣\nTabs {tab_count}"))).clicked() {
                            show_tabs = !show_tabs;
                            show_bookmarks = false;
                            show_history = false;
                        }
                        if ui.add_sized([width, 40.0], egui::Button::new("◷\nHistory")).clicked() {
                            show_history = !show_history;
                            show_bookmarks = false;
                            show_tabs = false;
                        }
                    });
                });

            if show_start_page {
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(9, 15, 26))
                            .inner_margin(egui::Margin::same(18)),
                    )
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            ui.add_space(16.0);
                            ui.vertical_centered(|ui| {
                                egui::Frame::new()
                                    .fill(egui::Color32::from_rgb(36, 87, 160))
                                    .corner_radius(egui::CornerRadius::same(22))
                                    .inner_margin(egui::Margin::same(13))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new("A")
                                                .size(40.0)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                        );
                                    });
                                ui.add_space(12.0);
                                ui.label(
                                    egui::RichText::new("The web, in a new light.")
                                        .size(23.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(235, 243, 255)),
                                );
                                ui.label(
                                    egui::RichText::new("Welcome to Aero Browser")
                                        .size(13.0)
                                        .color(egui::Color32::from_rgb(139, 164, 198)),
                                );
                            });

                            ui.add_space(28.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("QUICK ACCESS")
                                        .size(10.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(119, 151, 194)),
                                );
                                ui.add_space(5.0);
                                ui.label(
                                    egui::RichText::new("Your favourite places")
                                        .size(10.0)
                                        .color(egui::Color32::from_rgb(91, 116, 149)),
                                );
                            });
                            ui.add_space(10.0);

                            let shortcuts = [
                                ("G", "Google", "https://www.google.com/"),
                                ("▶", "YouTube", "https://www.youtube.com/"),
                                ("W", "Wikipedia", "https://www.wikipedia.org/"),
                                ("GH", "GitHub", "https://github.com/"),
                                ("R", "Reddit", "https://www.reddit.com/"),
                                ("D", "DuckDuckGo", "https://duckduckgo.com/"),
                            ];
                            for row in shortcuts.chunks(3) {
                                ui.horizontal(|ui| {
                                    let card_width = (ui.available_width() - 16.0) / 3.0;
                                    for (mark, title, url) in row {
                                        let fill = egui::Frame::new()
                                            .fill(egui::Color32::from_rgb(20, 31, 48))
                                            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(38, 54, 77)))
                                            .corner_radius(egui::CornerRadius::same(14))
                                            .inner_margin(egui::Margin::same(8));
                                        let clicked = fill.show(ui, |ui| {
                                            ui.set_min_width(card_width - 16.0);
                                            ui.set_min_height(66.0);
                                            ui.vertical_centered(|ui| {
                                                ui.label(
                                                    egui::RichText::new(*mark)
                                                        .size(21.0)
                                                        .strong()
                                                        .color(egui::Color32::from_rgb(128, 180, 255)),
                                                );
                                                ui.label(
                                                    egui::RichText::new(*title)
                                                        .size(10.0)
                                                        .color(egui::Color32::from_rgb(205, 218, 238)),
                                                );
                                            });
                                        });
                                        if ui.interact(
                                            clicked.response.rect,
                                            ui.id().with(*title),
                                            egui::Sense::click(),
                                        ).clicked() {
                                            navigate_to = Some((*url).to_owned());
                                        }
                                    }
                                });
                                ui.add_space(8.0);
                            }

                            ui.add_space(18.0);
                            egui::Frame::new()
                                .fill(egui::Color32::from_rgb(17, 27, 43))
                                .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(36, 52, 74)))
                                .corner_radius(egui::CornerRadius::same(14))
                                .inner_margin(egui::Margin::same(12))
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new("AERO TIP")
                                            .size(9.0)
                                            .strong()
                                            .color(egui::Color32::from_rgb(118, 159, 218)),
                                    );
                                    ui.label(
                                        egui::RichText::new("Type any website or search in the address bar above.")
                                            .size(11.0)
                                            .color(egui::Color32::from_rgb(176, 193, 216)),
                                    );
                                });
                        });
                    });
            }

            if show_menu {
                let mut close_menu = false;
                egui::Window::new("Aero menu")
                    .open(&mut show_menu)
                    .resizable(false)
                    .collapsible(false)
                    .show(ctx, |ui| {
                        if ui.button("＋  New tab").clicked() {
                            add_tab = true;
                            close_menu = true;
                        }
                        if ui.button("☆  Bookmarks").clicked() {
                            show_bookmarks = true;
                            close_menu = true;
                        }
                        if ui.button("◷  History").clicked() {
                            show_history = true;
                            close_menu = true;
                        }
                        if ui.button("⚙  Settings").clicked() {
                            show_settings = true;
                            close_menu = true;
                        }
                    });
                if close_menu {
                    show_menu = false;
                }
            }

            if show_settings {
                egui::Window::new("Settings")
                    .open(&mut show_settings)
                    .resizable(false)
                    .collapsible(false)
                    .show(ctx, |ui| {
                        ui.label("Appearance");
                        ui.horizontal(|ui| {
                            ui.label("Dark theme");
                            ui.checkbox(&mut dark_theme, "");
                        });
                        ui.separator();
                        ui.label("Search");
                        ui.label("Enter a website or type words in the address bar to search with DuckDuckGo.");
                    });
            }

            if show_bookmarks {
                let mut close_bookmarks = false;
                egui::Window::new("Saved pages")
                    .open(&mut show_bookmarks)
                    .resizable(false)
                    .collapsible(false)
                    .show(ctx, |ui| {
                        if bookmarks.is_empty() {
                            ui.label("No saved pages yet.");
                        }
                        for bookmark in &bookmarks {
                            ui.horizontal(|ui| {
                                if ui.button(&bookmark.title).clicked() {
                                    navigate_to = Some(bookmark.url.clone());
                                    close_bookmarks = true;
                                }
                                if ui.small_button("×").clicked() {
                                    remove_bookmark = Some(bookmark.url.clone());
                                }
                            });
                        }
                    });
                if close_bookmarks {
                    show_bookmarks = false;
                }
            }

            if show_history {
                let mut close_history = false;
                egui::Window::new("Recent history")
                    .open(&mut show_history)
                    .resizable(false)
                    .collapsible(false)
                    .show(ctx, |ui| {
                        if history.is_empty() {
                            ui.label("Your visited pages will appear here.");
                        }
                        for entry in history.iter().take(40) {
                            if ui.button(format!("{}\\n{}", entry.title, entry.url)).clicked() {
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
                egui::Window::new("Your tabs")
                    .open(&mut show_tabs)
                    .resizable(false)
                    .collapsible(false)
                    .show(ctx, |ui| {
                        for (index, title, blank) in &tabs {
                            ui.horizontal(|ui| {
                                let label = if *blank { "New tab".to_owned() } else { title.clone() };
                                if ui.button(format!("{}  {}", if *index == self.active_tab { "●" } else { "○" }, label)).clicked() {
                                    selected_tab = Some(*index);
                                    close_tabs = true;
                                }
                                if ui.small_button("×").clicked() {
                                    close_tab = Some(*index);
                                }
                            });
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
        self.show_menu = show_menu;
        self.show_settings = show_settings;
        self.dark_theme = dark_theme;

        if let Some(url) = remove_bookmark {
            self.store.remove_bookmark(&url);
        }
        if let Some(url) = navigate_to {
            self.navigate(&url);
        }
        if go_home {
            if let Some(webview) = self.active_webview() {
                webview.load(Url::parse(BLANK_URL).expect("valid blank URL"));
            }
            self.address.clear();
            self.show_start_page = true;
            self.shared.window.request_redraw();
        }
        if let Some(index) = selected_tab {
            self.switch_tab(index);
        }
        if let Some(index) = close_tab {
            let mut webviews = self.shared.webviews.borrow_mut();
            if webviews.len() > 1 && index < webviews.len() {
                webviews.remove(index);
                if self.active_tab >= webviews.len() {
                    self.active_tab = webviews.len() - 1;
                } else if index < self.active_tab {
                    self.active_tab -= 1;
                } else if index == self.active_tab {
                    self.active_tab = index.min(webviews.len() - 1);
                }
                if let Some(active) = webviews.get(self.active_tab) {
                    active.show();
                    let active_url = active.url();
                    self.show_start_page = active_url
                        .as_ref()
                        .is_none_or(|url| url.as_str() == BLANK_URL);
                    self.address = active_url
                        .filter(|url| url.as_str() != BLANK_URL)
                        .map(|url| url.to_string())
                        .unwrap_or_default();
                }
            }
        }
        if add_tab {
            self.new_tab(Url::parse(BLANK_URL).expect("valid blank URL"));
        }
        if add_bookmark {
            if let Some(webview) = self.active_webview() {
                if let Some(url) = webview.url().filter(|url| url.as_str() != BLANK_URL) {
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
        self.shared.servo.spin_event_loop();
        self.shared.window.request_redraw();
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

fn aero_visuals(dark: bool) -> egui::Visuals {
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    if dark {
        visuals.panel_fill = egui::Color32::from_rgb(12, 19, 32);
        visuals.window_fill = egui::Color32::from_rgb(18, 29, 46);
        visuals.extreme_bg_color = egui::Color32::from_rgb(8, 13, 23);
        visuals.faint_bg_color = egui::Color32::from_rgb(34, 46, 66);
        visuals.override_text_color = Some(egui::Color32::from_rgb(236, 242, 252));
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(29, 43, 66);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(48, 70, 105);
        visuals.widgets.active.bg_fill = egui::Color32::from_rgb(58, 105, 168);
    }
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
