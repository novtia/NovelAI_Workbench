//! 本地漫画对话框检测（ONNX Runtime / RT-DETR-v2）、智能气泡洗白与中文嵌字排版引擎。

pub mod bubble_draw;
pub mod cleaner;
pub mod detector;
pub mod typesetter;

use serde::{Deserialize, Serialize};

/// 检测到的漫画区域类别（对应 `ogkalu/comic-text-and-bubble-detector` 的 `id2label`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BubbleKind {
    Bubble,
    TextBubble,
    TextFree,
}

impl BubbleKind {
    pub fn from_class_id(id: i64) -> Option<Self> {
        match id {
            0 => Some(Self::Bubble),
            1 => Some(Self::TextBubble),
            2 => Some(Self::TextFree),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bubble => "bubble",
            Self::TextBubble => "text_bubble",
            Self::TextFree => "text_free",
        }
    }
}

/// 排版方向：日漫标准竖排（从右到左列）或横排（从左到右行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextDirection {
    Vertical,
    Horizontal,
}

/// 检测出的单个漫画对话框/文本区域。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BubbleBox {
    /// 1-based 编号（按漫画阅读顺序排序：从上到下、同排从右到左）。
    pub id: usize,
    pub kind: BubbleKind,
    pub score: f32,
    /// 原图像素坐标 `[x1, y1, x2, y2]`。
    pub bbox: [u32; 4],
    /// 建议排版方向（竖长气泡为 `vertical`，宽扁气泡为 `horizontal`）。
    pub suggested_direction: TextDirection,
}

impl BubbleBox {
    pub fn width(&self) -> u32 {
        self.bbox[2].saturating_sub(self.bbox[0])
    }

    pub fn height(&self) -> u32 {
        self.bbox[3].saturating_sub(self.bbox[1])
    }
}

/// 单条嵌字指令。
#[derive(Debug, Clone)]
pub struct TypesetSpec {
    pub bbox: [u32; 4],
    pub text: String,
    pub direction: TextDirection,
    pub clean: bool,
    pub font_size: Option<f32>,
    /// 文字颜色 `[r, g, b]`；为 `None` 时根据气泡底色自动选择（浅底黑字、深底白字）。
    pub color: Option<[u8; 3]>,
    /// 是否绘制文字描边（在深色/复杂背景上提高可读性）。
    pub stroke: bool,
}
