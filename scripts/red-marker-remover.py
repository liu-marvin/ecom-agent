#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""红色标记自动移除工具。

识别并删除图像中由用户用红色圆/矩形标记出的色块区域：
检测图像上的红色圈选轮廓，定位其包围的目标色块范围，
将该区域内像素移除或用背景填充，保留图像其余部分不变。

仅依赖 Pillow + numpy + scipy（不使用 OpenCV，体积更小；
可选地 `--inpaint` 模式在无 OpenCV 时自动降级为简易实现）。

使用示例
--------
1) 默认背景填充（最适合 UI 截图的大面积色块场景）：
   python red-marker-remover.py input.jpg output.png

2) 用周围像素扩散方式修补（无 OpenCV 时自动降级为均值近似）：
   python red-marker-remover.py input.jpg output.png --mode inpaint --blur-radius 6

3) 将红圈围合区域置为透明（仅 PNG/WEBP 生效，输出 RGBA）：
   python red-marker-remover.py input.jpg output.png --mode transparent --verbose
"""
from __future__ import annotations

import argparse
import sys
import time
from pathlib import Path
from typing import Tuple

import numpy as np
from PIL import Image, ImageFilter

# scipy 为可选依赖：优先使用以获得更鲁棒的填洞/膨胀；缺失时降级为 PIL 方案。
try:
    from scipy import ndimage  # type: ignore
    HAVE_SCIPY: bool = True
except Exception:  # pragma: no cover - 仅作降级保护
    HAVE_SCIPY = False


# --------------------------------------------------------------------------- #
# 红色像素检测
# --------------------------------------------------------------------------- #
def detect_red_mask(rgb: np.ndarray) -> np.ndarray:
    """综合 RGB 阈值与 HSV 角度判断红色像素，返回布尔掩码。

    RGB 规则覆盖纯红/深红/略偏粉的变化；HSV 规则补充色相角度判定，
    二者任一成立即视为红色，提升对拍摄/截图色彩偏移的鲁棒性。
    """
    r = rgb[:, :, 0].astype(np.int16)
    g = rgb[:, :, 1].astype(np.int16)
    b = rgb[:, :, 2].astype(np.int16)

    # 规则一：RGB 空间阈值（纯红/深红/略偏粉）
    rgb_red = (r > 140) & (g < 110) & (b < 110) & (r - np.maximum(g, b) > 60)

    # 规则二：HSV 空间阈值（色相 0~12° 或 168~180°，饱和度 > 0.8）
    rn = rgb[:, :, 0].astype(np.float32) / 255.0
    gn = rgb[:, :, 1].astype(np.float32) / 255.0
    bn = rgb[:, :, 2].astype(np.float32) / 255.0
    maxc = np.maximum(np.maximum(rn, gn), bn)
    minc = np.minimum(np.minimum(rn, gn), bn)
    delta = maxc - minc

    hue = np.zeros_like(maxc)
    mask_r = (maxc == rn) & (delta > 0)
    mask_g = (maxc == gn) & (delta > 0)
    mask_b = (maxc == bn) & (delta > 0)
    hue[mask_r] = 60.0 * (((gn[mask_r] - bn[mask_r]) / delta[mask_r]) % 1.0)
    hue[mask_g] = 60.0 * ((bn[mask_g] - rn[mask_g]) / delta[mask_g] + 2.0)
    hue[mask_b] = 60.0 * ((rn[mask_b] - gn[mask_b]) / delta[mask_b] + 4.0)

    sat = np.zeros_like(maxc)
    nz = maxc > 0
    sat[nz] = delta[nz] / maxc[nz]

    hsv_red = ((hue <= 12) | ((hue >= 168) & (hue <= 180))) & (sat > 0.8)
    return rgb_red | hsv_red


# --------------------------------------------------------------------------- #
# 形态学操作（scipy 优先，PIL 降级）
# --------------------------------------------------------------------------- #
def fill_holes(mask: np.ndarray) -> np.ndarray:
    """对红色掩码填洞，得到红圈围合的完整区域。"""
    if HAVE_SCIPY:
        return ndimage.binary_fill_holes(mask)
    # 降级：无 scipy 时通过重度膨胀近似（红圈细线场景下足以闭合区域）。
    return dilate_mask(mask, iterations=8)


def dilate_mask(mask: np.ndarray, iterations: int) -> np.ndarray:
    """对布尔掩码执行膨胀，iterations 控制膨胀半径。"""
    if iterations <= 0:
        return mask
    if HAVE_SCIPY:
        struct = ndimage.generate_binary_structure(2, 2)  # 8 邻域
        return ndimage.binary_dilation(mask, structure=struct, iterations=iterations)
    # 降级：PIL MaxFilter 多次膨胀近似
    img = Image.fromarray((mask.astype(np.uint8)) * 255, mode="L")
    for _ in range(iterations):
        img = img.filter(ImageFilter.MaxFilter(3))
    return np.array(img).astype(bool)


# --------------------------------------------------------------------------- #
# 三种填充模式
# --------------------------------------------------------------------------- #
def sample_background_color(rgb: np.ndarray, removal: np.ndarray,
                            red_mask: np.ndarray, ring_width: int) -> np.ndarray:
    """在移除区外扩 ring_width 像素的背景环上取中位 RGB 颜色。

    ring_width 需大于膨胀次数，确保采样到的纯背景；并排除残存红色像素。
    """
    outer = dilate_mask(removal, ring_width)
    ring = outer & ~removal & ~red_mask
    if ring.sum() < 100:  # 回退：放宽到移除区外环，仍排除红
        ring = outer & ~red_mask
    if ring.sum() < 100:  # 再回退：全图背景中位
        ring = ~red_mask
    pixels = rgb[ring]
    # 沿像素轴取中位数，得到 (3,) 颜色
    return np.median(pixels, axis=0).astype(np.uint8)


def fill_background(rgb: np.ndarray, removal: np.ndarray,
                    red_mask: np.ndarray, ring_width: int) -> np.ndarray:
    """背景填充模式：用采样到的背景色铺满移除区域。"""
    color = sample_background_color(rgb, removal, red_mask, ring_width)
    out = rgb.copy()
    out[removal] = color
    return out


def fill_inpaint(rgb: np.ndarray, removal: np.ndarray, red_mask: np.ndarray,
                 ring_width: int, blur_radius: int) -> np.ndarray:
    """修补模式：先中和红圈再轻度平滑，将移除区域替换为平滑结果（均值近似 inpaint）。

    若直接用含红的图像平滑，红圈外边缘的红色会渗入修补区；因此先把红像素用背景色
    替换，再 BoxBlur 平滑（无 OpenCV 时 PIL 实现，自动降级），保证修补区无残留红色。
    """
    neutral = rgb.copy()
    neutral[red_mask] = sample_background_color(rgb, removal, red_mask, ring_width)
    base = Image.fromarray(neutral, mode="RGB")
    blurred = base.filter(ImageFilter.BoxBlur(blur_radius))
    blur_arr = np.array(blurred)
    out = rgb.copy()
    out[removal] = blur_arr[removal]
    return out


def fill_transparent(rgb: np.ndarray, removal: np.ndarray) -> np.ndarray:
    """透明模式：将移除区域 alpha 置 0，返回 RGBA 数组。"""
    rgba = np.dstack([rgb, np.full(rgb.shape[:2], 255, dtype=np.uint8)])
    rgba[removal, 3] = 0
    return rgba


def is_alpha_supported(output_path: str) -> bool:
    """仅 PNG/WEBP 等支持 alpha 通道的格式才启用透明模式。"""
    return Path(output_path).suffix.lower() in {".png", ".webp"}


# --------------------------------------------------------------------------- #
# 主流程
# --------------------------------------------------------------------------- #
def process_image(input_path: str, output_path: str, mode: str,
                  dilation: int = 4, ring_width: int = 20,
                  blur_radius: int = 5, verbose: bool = False) -> bool:
    """处理单张图像，返回是否真正发生了移除（False 表示仅原样输出）。"""
    t_total = time.time()
    img = Image.open(input_path)
    base = img.convert("RGB")
    rgb = np.array(base)

    t0 = time.time()
    red_mask = detect_red_mask(rgb)
    t_detect = time.time() - t0

    red_count = int(red_mask.sum())
    if verbose:
        print(f"[detect] 红色像素: {red_count}, 耗时 {t_detect * 1000:.1f} ms")

    if red_count == 0:
        print(f"[warn] 未在图像中检测到红色标记: {input_path}，按原图输出。")
        base.save(output_path)
        return False

    t0 = time.time()
    filled = fill_holes(red_mask)
    removal = dilate_mask(filled, dilation)
    t_build = time.time() - t0
    if verbose:
        print(f"[mask] 移除像素: {int(removal.sum())}, 耗时 {t_build * 1000:.1f} ms")

    if mode == "background":
        out_arr = fill_background(rgb, removal, red_mask, ring_width)
        result = Image.fromarray(out_arr, mode="RGB")
    elif mode == "inpaint":
        out_arr = fill_inpaint(rgb, removal, red_mask, ring_width, blur_radius)
        result = Image.fromarray(out_arr, mode="RGB")
    elif mode == "transparent":
        if is_alpha_supported(output_path):
            out_arr = fill_transparent(rgb, removal)
            result = Image.fromarray(out_arr, mode="RGBA")
        else:
            print(f"[warn] 输出格式不支持 alpha，透明模式回退为背景填充: {output_path}")
            out_arr = fill_background(rgb, removal, red_mask, ring_width)
            result = Image.fromarray(out_arr, mode="RGB")
    else:  # pragma: no cover - argparse 已约束
        raise ValueError(f"未知模式: {mode}")

    result.save(output_path)
    if verbose:
        print(f"[done] 总耗时 {(time.time() - t_total) * 1000:.1f} ms -> {output_path}")
    return True


def parse_args(argv: list[str]) -> argparse.Namespace:
    """解析命令行参数。"""
    parser = argparse.ArgumentParser(
        description="移除图像中红色圈选标记围合的区域（背景填充/修补/透明）。")
    parser.add_argument("input", help="输入图像路径（PNG/JPG/WEBP/BMP/TIFF 等）")
    parser.add_argument("output", help="输出图像路径（格式按扩展名推断）")
    parser.add_argument("--mode", choices=["background", "inpaint", "transparent"],
                        default="background", help="填充模式（默认 background）")
    parser.add_argument("--dilation", type=int, default=4,
                        help="移除区膨胀次数，确保吃进红圈外边缘（默认 4）")
    parser.add_argument("--sample-ring", type=int, default=20,
                        help="背景采样环外扩像素，须大于 --dilation（默认 20）")
    parser.add_argument("--blur-radius", type=int, default=5,
                        help="inpaint 模式平滑半径（默认 5）")
    parser.add_argument("--verbose", action="store_true", help="打印像素计数与耗时")
    return parser.parse_args(argv)


def main(argv: list[str]) -> int:
    """程序入口，返回进程退出码。"""
    args = parse_args(argv)
    try:
        process_image(args.input, args.output, args.mode,
                      dilation=args.dilation, ring_width=args.sample_ring,
                      blur_radius=args.blur_radius, verbose=args.verbose)
        return 0
    except FileNotFoundError as exc:
        print(f"[error] 找不到文件: {exc}", file=sys.stderr)
        return 2
    except Exception as exc:  # 不抛 silent 异常，给出可读错误信息
        print(f"[error] 处理失败: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
