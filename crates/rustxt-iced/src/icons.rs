//! Small vector controls. Their geometry does not depend on the UI font.
use iced::{widget::svg, Theme};

#[derive(Clone, Copy)]
pub enum Icon {
    Close,
    Plus,
    Minus,
    Up,
    Down,
    Left,
    Right,
    Search,
    Check,
    Sun,
    Moon,
    DotsVertical,
}

pub fn icon<'a>(kind: Icon) -> svg::Svg<'a> {
    icon_with(kind, 16.0, 1.0, None)
}

pub fn icon_soft<'a>(kind: Icon, size: f32, weight: f32, hover_weight: f32) -> svg::Svg<'a> {
    icon_with(kind, size, weight, Some(hover_weight))
}

fn icon_with<'a>(kind: Icon, size: f32, weight: f32, hover_weight: Option<f32>) -> svg::Svg<'a> {
    let path = match kind {
        Icon::Close => "<path d='M5 5l6 6m0-6l-6 6'/>",
        Icon::Plus => "<path d='M8 2v12M2 8h12'/>",
        Icon::Minus => "<path d='M3 8h10'/>",
        Icon::Up => "<path d='M2 11l6-6 6 6'/>",
        Icon::Down => "<path d='M2 5l6 6 6-6'/>",
        Icon::Left => "<path d='M10 4L6 8l4 4'/>",
        Icon::Right => "<path d='M6 4l4 4-4 4'/>",
        Icon::Search => "<circle cx='6.5' cy='6.5' r='5'/><path d='M10.5 10.5L14 14'/>",
        Icon::Check => "<path d='M3 8l3 3 7-7'/>",
        Icon::Sun => "<circle cx='8' cy='8' r='3'/><path d='M8 2v1M8 13v1M2 8h1M13 8h1M3.8 3.8l.7.7M11.5 11.5l.7.7M12.2 3.8l-.7.7M4.5 11.5l-.7.7'/>",
        Icon::Moon => "<path d='M12.5 9.8A5.5 5.5 0 0 1 6.2 3.5a5.5 5.5 0 1 0 6.3 6.3z'/>",
        Icon::DotsVertical => "<circle cx='8' cy='3.5' r='1.2' fill='black' stroke='none'/><circle cx='8' cy='8' r='1.2' fill='black' stroke='none'/><circle cx='8' cy='12.5' r='1.2' fill='black' stroke='none'/>",
    };
    svg(svg::Handle::from_memory(format!("<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16' viewBox='0 0 16 16'><g fill='none' stroke='black' stroke-width='2' stroke-linecap='round' stroke-linejoin='round'>{path}</g></svg>").into_bytes()))
        .width(size)
        .height(size)
        .style(move |theme: &Theme, status| {
            let w = match (status, hover_weight) {
                (svg::Status::Hovered, Some(hover)) => hover,
                _ => weight,
            };
            let p = theme.palette();
            let color = iced::Color::from_rgb(
                p.background.r + (p.text.r - p.background.r) * w,
                p.background.g + (p.text.g - p.background.g) * w,
                p.background.b + (p.text.b - p.background.b) * w,
            );
            svg::Style { color: Some(color) }
        })
}

pub fn app_icon() -> Option<iced::window::Icon> {
    const SIZE: u32 = 64;
    const RGBA: &[u8] = include_bytes!("../../../data/icons/com.tsubaie.rustxt.rgba");
    iced::window::icon::from_rgba(RGBA.to_vec(), SIZE, SIZE).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_icon_loads_embedded_rgba() {
        assert!(app_icon().is_some());
    }
}
