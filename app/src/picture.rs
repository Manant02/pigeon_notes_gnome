//! A picture in a rendered note: as wide as the picture, narrower when the column is, with the
//! height following from its aspect ratio.
//!
//! A `GtkPicture` in an `AdwClamp` was used before, but its height for a given width depends on
//! how the parent measures it: some pictures came out as small thumbnails, others not at all.
//! This widget answers the height-for-width question directly, so the layout can't shrink it.

use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct Picture {
        pub texture: RefCell<Option<gdk::Texture>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Picture {
        const NAME: &'static str = "PigeonPicture";
        type Type = super::Picture;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Picture {}

    impl WidgetImpl for Picture {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some((w, h)) = self.size() else { return (0, 0, -1, -1) };
            match orientation {
                gtk::Orientation::Horizontal => (1, w, -1, -1),
                _ => {
                    let height = fit(w, h, for_size).1;
                    (height, height, -1, -1)
                }
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(texture) = self.texture.borrow().clone() else { return };
            let (width, height) = fit(texture.width(), texture.height(), self.obj().width());
            let rect = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
            snapshot.append_scaled_texture(&texture, gtk::gsk::ScalingFilter::Trilinear, &rect);
        }
    }

    impl Picture {
        fn size(&self) -> Option<(i32, i32)> {
            self.texture.borrow().as_ref().map(|t| (t.width().max(1), t.height().max(1)))
        }
    }
}

glib::wrapper! {
    pub struct Picture(ObjectSubclass<imp::Picture>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Picture {
    pub fn new(texture: &gdk::Texture) -> Self {
        let p: Self = glib::Object::new();
        p.imp().texture.replace(Some(texture.clone()));
        p.set_halign(gtk::Align::Start);
        p.set_overflow(gtk::Overflow::Hidden);
        p
    }
}

/// The size of a `w`×`h` picture shown at most `room` wide (any width when `room` is negative),
/// never larger than it is.
fn fit(w: i32, h: i32, room: i32) -> (i32, i32) {
    let width = if room < 0 { w } else { w.min(room) }.max(1);
    (width, ((width as i64 * h as i64) / w.max(1) as i64).max(1) as i32)
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn pictures_fit_the_column_and_keep_their_shape() {
        assert_eq!(fit(2400, 1500, 800), (800, 500));
        assert_eq!(fit(400, 300, 800), (400, 300), "never enlarged");
        assert_eq!(fit(1080, 2400, -1), (1080, 2400));
        assert_eq!(fit(1000, 1, 10), (10, 1), "never zero high");
    }
}
