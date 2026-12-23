//! Speed spike: one folder in a virtualised list. Set BENCH=1 to scroll, report and exit.
use gtk::{gio, glib, prelude::*, subclass::prelude::*};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{atomic::AtomicBool, Arc},
    time::Instant,
};

mod imp {
    use super::*;
    /// A row object holds only its index; GTK creates one per visible row.
    #[derive(Default)]
    pub struct RowObject {
        pub index: std::cell::Cell<u32>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for RowObject {
        const NAME: &'static str = "FmRow";
        type Type = super::RowObject;
    }
    impl ObjectImpl for RowObject {}

    #[derive(Default)]
    pub struct FileModel {
        pub list: RefCell<Rc<listing::Listing>>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for FileModel {
        const NAME: &'static str = "FmModel";
        type Type = super::FileModel;
        type Interfaces = (gio::ListModel,);
    }
    impl ObjectImpl for FileModel {}
    impl ListModelImpl for FileModel {
        fn item_type(&self) -> glib::Type {
            super::RowObject::static_type()
        }
        fn n_items(&self) -> u32 {
            self.list.borrow().len() as u32
        }
        fn item(&self, i: u32) -> Option<glib::Object> {
            (i < self.n_items()).then(|| {
                let o: super::RowObject = glib::Object::new();
                o.imp().index.set(i);
                o.upcast()
            })
        }
    }
}
glib::wrapper! { pub struct RowObject(ObjectSubclass<imp::RowObject>); }
glib::wrapper! { pub struct FileModel(ObjectSubclass<imp::FileModel>) @implements gio::ListModel; }

type Text = fn(&listing::Listing, usize) -> String;

fn column(title: &str, model: &FileModel, text: Text) -> gtk::ColumnViewColumn {
    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(|_, it| {
        let l = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        it.downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&l));
    });
    let model = model.downgrade();
    f.connect_bind(move |_, it| {
        let it = it.downcast_ref::<gtk::ListItem>().unwrap();
        let (Some(m), Some(row), Some(label)) = (
            model.upgrade(),
            it.item().and_downcast::<RowObject>(),
            it.child().and_downcast::<gtk::Label>(),
        ) else {
            return;
        };
        // set_text, never set_markup: file names are untrusted.
        label.set_text(&text(
            &m.imp().list.borrow(),
            row.imp().index.get() as usize,
        ));
    });
    gtk::ColumnViewColumn::new(Some(title), Some(f))
}

fn rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS"))?
                .split_whitespace()
                .nth(1)?
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(0)
        / 1024
}

fn main() -> glib::ExitCode {
    let t0 = Instant::now();
    let path = std::env::args_os()
        .nth(1)
        .map_or_else(glib::home_dir, PathBuf::from);
    let app = gtk::Application::builder()
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| {
        let model: FileModel = glib::Object::new();
        let view = gtk::ColumnView::new(Some(gtk::MultiSelection::new(Some(model.clone()))));
        let name = column("Name", &model, |l, i| String::from_utf8_lossy(l.name(i)).into_owned());
        name.set_expand(true);
        view.append_column(&name);
        view.append_column(&column("Size", &model, |l, i| if l.row(i).is_dir { String::new() } else { glib::format_size(l.row(i).size).into() }));
        view.append_column(&column("Modified", &model, |l, i| glib::DateTime::from_unix_local(l.row(i).mtime)
            .and_then(|d| d.format("%Y-%m-%d %H:%M")).map(Into::into).unwrap_or_default()));
        let scroll = gtk::ScrolledWindow::builder().child(&view).build();
        let win = gtk::ApplicationWindow::builder().application(app).title("Files").default_width(1000).default_height(700).child(&scroll).build();
        win.present();
        let path = path.clone();
        glib::spawn_future_local(async move {
            glib::timeout_future(std::time::Duration::from_millis(300)).await;
            let empty = rss_mb();
            let t = Instant::now();
            let r = gio::spawn_blocking(move || listing::read(&path, &Arc::new(AtomicBool::new(false))).map(|l| l.map(|mut l| { l.sort_by_name(); l }))).await;
            let l = match r { Ok(Ok(Some(l))) => l, other => { eprintln!("could not read folder: {:?}", other.map(|x| x.map(|_| ()))); return } };
            let (n, loaded) = (l.len() as u32, t.elapsed());
            *model.imp().list.borrow_mut() = Rc::new(l);
            model.items_changed(0, 0, n);
            next_frame(&view).await;
            let shown = t.elapsed();
            if std::env::var_os("BENCH").is_none() { return }
            let adj = scroll.vadjustment();
            let mut ms: Vec<f64> = Vec::new();
            for i in 0..200 {
                let f = Instant::now();
                adj.set_value((adj.upper() - adj.page_size()) * f64::from(i * 37 % 200) / 200.0);
                next_frame(&view).await;
                ms.push(f.elapsed().as_secs_f64() * 1e3);
            }
            ms.sort_by(f64::total_cmp);
            println!("files={n} read+sort={}ms shown={}ms jump_p50={:.1}ms jump_p95={:.1}ms rss_empty={empty}MB rss_loaded={}MB since_start={}ms",
                loaded.as_millis(), shown.as_millis(), ms[100], ms[190], rss_mb(), t0.elapsed().as_millis());
            if std::env::var_os("HOLD").is_none() { win.close(); }
        });
    });
    app.run_with_args::<&str>(&[])
}

/// Resolves after the next frame has been laid out and painted.
async fn next_frame(w: &impl IsA<gtk::Widget>) {
    let clock = w.as_ref().frame_clock().expect("window is shown");
    let (tx, rx) = futures_channel::oneshot::channel::<()>();
    let tx = RefCell::new(Some(tx));
    let id = clock.connect_after_paint(move |_| {
        if let Some(tx) = tx.take() {
            let _ = tx.send(());
        }
    });
    clock.request_phase(gtk::gdk::FrameClockPhase::PAINT);
    w.as_ref().queue_draw();
    let _ = rx.await;
    clock.disconnect(id);
}
