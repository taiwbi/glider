use std::cell::Cell;
use std::cell::RefCell;

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use super::cell::AlbumCell;
use crate::utils;

const MAX_WIDTH: i32 = 360;
const MIN_WIDTH: i32 = 150;
const MAX_ROW_HEIGHT: i32 = 350;
const GAP: i32 = 2;

mod imp {
    use super::*;

    #[derive(Debug)]
    pub(crate) struct AlbumMosaic {
        pub(super) max_width: Cell<i32>,
        pub(super) custom_ratios: RefCell<Vec<(glib::WeakRef<gtk::Widget>, f64)>>,
    }

    impl Default for AlbumMosaic {
        fn default() -> Self {
            Self {
                max_width: Cell::new(MAX_WIDTH),
                custom_ratios: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AlbumMosaic {
        const NAME: &'static str = "PaplAlbumMosaic";
        type Type = super::AlbumMosaic;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("albummosaic");
        }
    }

    impl ObjectImpl for AlbumMosaic {
        fn constructed(&self) {
            self.parent_constructed();

            self.obj().set_overflow(gtk::Overflow::Hidden);
        }

        fn dispose(&self) {
            self.custom_ratios.borrow_mut().clear();
            utils::unparent_children(&*self.obj());
        }
    }

    impl WidgetImpl for AlbumMosaic {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let max_width = self.max_width.get();
            if orientation == gtk::Orientation::Horizontal {
                (MIN_WIDTH.min(max_width), max_width, -1, -1)
            } else if for_size < 0 {
                let ratios = self.obj().aspect_ratios();
                let min_height = layout(&ratios, MIN_WIDTH.min(max_width))
                    .last()
                    .map(|(_, y, _, h)| y + h)
                    .unwrap_or_default();
                let nat_height = layout(&ratios, max_width)
                    .last()
                    .map(|(_, y, _, h)| y + h)
                    .unwrap_or_default();

                (min_height.min(nat_height), nat_height, -1, -1)
            } else {
                let height = layout(&self.obj().aspect_ratios(), for_size.min(max_width))
                    .last()
                    .map(|(_, y, _, h)| y + h)
                    .unwrap_or_default();

                (height, height, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let obj = self.obj();
            let rects = layout(&obj.aspect_ratios(), width);

            let mut child = obj.first_child();
            for (x, y, w, h) in rects {
                let Some(cell) = child else {
                    break;
                };

                cell.size_allocate(&gdk::Rectangle::new(x, y, w, h), -1);
                child = cell.next_sibling();
            }
        }

        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }
    }
}

glib::wrapper! {
    pub(crate) struct AlbumMosaic(ObjectSubclass<imp::AlbumMosaic>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for AlbumMosaic {
    fn default() -> Self {
        Self::new()
    }
}

impl AlbumMosaic {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn set_max_width(&self, max_width: i32) {
        self.imp().max_width.set(max_width);
        self.queue_resize();
    }

    pub(crate) fn add_cell(&self, cell: &AlbumCell) {
        cell.set_parent(self);
        self.queue_resize();
    }

    pub(crate) fn add_widget(&self, widget: &impl IsA<gtk::Widget>, aspect_ratio: f64) {
        let weak = glib::WeakRef::new();
        weak.set(Some(widget.upcast_ref()));
        self.imp()
            .custom_ratios
            .borrow_mut()
            .push((weak, aspect_ratio.clamp(0.4, 2.5)));
        widget.set_parent(self);
        self.queue_resize();
    }

    fn aspect_ratios(&self) -> Vec<f64> {
        let mut ratios = vec![];
        let custom = self.imp().custom_ratios.borrow();

        let mut child = self.first_child();
        while let Some(cell) = child {
            if let Some(album_cell) = cell.downcast_ref::<AlbumCell>() {
                ratios.push(album_cell.aspect_ratio());
            } else if let Some((_, ratio)) = custom
                .iter()
                .find(|(weak, _)| weak.upgrade().as_ref() == Some(&cell))
            {
                ratios.push(*ratio);
            } else {
                ratios.push(1.0);
            }
            child = cell.next_sibling();
        }

        ratios
    }
}

/// Distributes album items over rows, computing rectangles with widths proportional to aspect ratios.
fn layout(ratios: &[f64], width: i32) -> Vec<(i32, i32, i32, i32)> {
    let mut rects = Vec::with_capacity(ratios.len());
    let mut index = 0;
    let mut y = 0;

    for count in row_counts(ratios.len()) {
        let row = &ratios[index..index + count];
        let available = width - GAP * (count as i32 - 1);
        let sum: f64 = row.iter().sum();
        let min_height = (width / 4).min(MAX_ROW_HEIGHT);
        let height = ((available as f64 / sum) as i32).clamp(min_height, MAX_ROW_HEIGHT);

        let mut x = 0;
        for (i, ratio) in row.iter().enumerate() {
            // The last item in a row takes up the remaining space so that
            // rounding never leaves a stray column of pixels.
            let item_width = if i == count - 1 {
                width - x
            } else {
                (available as f64 * ratio / sum) as i32
            };

            rects.push((x, y, item_width, height));
            x += item_width + GAP;
        }

        y += height + GAP;
        index += count;
    }

    rects
}

fn row_counts(n: usize) -> Vec<usize> {
    match n {
        0 => vec![],
        1 => vec![1],
        2 => vec![2],
        3 => vec![1, 2],
        4 => vec![2, 2],
        n => {
            let mut counts = match n % 3 {
                1 => vec![2, 2],
                2 => vec![2],
                _ => vec![],
            };
            counts.extend(std::iter::repeat(3).take((n - counts.iter().sum::<usize>()) / 3));
            counts
        }
    }
}
