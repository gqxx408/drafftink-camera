pub mod doc_camera;
pub mod mock;
pub mod null;
pub mod seewo_camera;
pub mod seewo_hid;

pub use doc_camera::{CameraStatus, DocCamera, FocusMode};
pub use mock::MockDocCamera;
pub use null::NullDocCamera;
