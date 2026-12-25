"""
人声分离模块 — 基于 audio-separator 的 BS-RoFormer (SDR 12.97)。
当前最高质量的人声分离模型之一，Apple Silicon MPS + CoreML 原生加速。
"""

import os
import logging
import math
import sys
import time
import shutil
import tempfile

# 线程数一律由宿主（src-tauri/src/python.rs common_env）按实时资源下发；这里只是
# 直接跑脚本时的兜底。注意：分离的关键路径是 MPS 串行前向，实测全程进程只占
# 0.04 个核，所以调线程数对分离速度几乎没有影响，兜底值不必过度设计。
os.environ.setdefault("KMP_DUPLICATE_LIB_OK", "TRUE")
_fallback_threads = str(max(2, (os.cpu_count() or 4) // 2))
for _var in ("OMP_NUM_THREADS", "MKL_NUM_THREADS", "OPENBLAS_NUM_THREADS"):
    os.environ.setdefault(_var, _fallback_threads)

logger = logging.getLogger(__name__)

_SEPARATOR = None
_env_data = os.environ.get("RVC_DATA_DIR")
if _env_data:
    _MODEL_DIR = os.path.join(_env_data, "assets", "uvr_models")
else:
    _MODEL_DIR = os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(__file__))), "assets", "uvr_models")
_DEFAULT_MODEL = "model_bs_roformer_ep_317_sdr_12.9755.ckpt"

# RoFormer 分块重叠的目标秒数。audio-separator 0.44.2 的 overlap 参数名义单位是秒，
# 但实际被当成「步进」使用（step = min(overlap * sr, chunk)），所以旧代码把 overlap
# 设成 chunk/sr 才是零重叠。这里改成让 step = chunk - 2s，得到约 2s 的真实重叠；
# 0.47+ 已把 overlap 语义改成「重叠窗口数」（读 yaml 的 num_overlap），本换算届时必须
# 重写。可用 VOXRIL_SEP_OVERLAP_SECONDS 覆盖（0 = 临时退回零重叠，仅用于对照/排障）。
_DEFAULT_SEP_OVERLAP_SECONDS = 2.0
_SEP_OVERLAP_ENV = "VOXRIL_SEP_OVERLAP_SECONDS"

os.makedirs(_MODEL_DIR, exist_ok=True)


def _emit_progress(msg, file_tag="", step="", current=0, total=0, percent=None):
    """向宿主上报进度或日志。

    - 不带 step 的行是普通日志（宿主按 kind=log 转发，不会改变进度百分比）。
    - 带 step 的行是数值进度：`[step] current/total pct% msg`；percent 可由调用方
      指定，用于把模型加载/推理等阶段映射到同一阶段的 0-100 区间。
    """
    tag = f"[UVR_PROGRESS]{file_tag}"
    if step and (total or percent is not None):
        tag += f"[{step}]"
        pct = int(percent) if percent is not None else int(current / max(total, 1) * 100)
        sys.stdout.write(f"{tag} {current}/{total} {pct}% {msg}\n")
    else:
        sys.stdout.write(f"{tag} {msg}\n")
    sys.stdout.flush()


class _SegmentProgressTqdm:
    """替换 audio-separator.demix 里的 tqdm，把真实分块进度接进本项目日志。

    audio-separator 0.44.2 的 RoFormer demix 是：
        for i in tqdm(range(0, samples, step)):
            x = model_run(part); result = overlap_add(...)

    这里不修改第三方库文件，只在分离期间临时替换 `mdxc_separator.tqdm`。
    每完成一个分块（yield 后循环体执行完再回到生成器）才上报一次，百分比映射到
    分离阶段的 15% → 100%（模型加载/准备占前 15%），是真实已完成块数而非定时动画。
    """

    def __init__(self, iterable=None, *args, **kwargs):
        self._iterable = iterable if iterable is not None else []
        self.total = len(self._iterable) if hasattr(self._iterable, "__len__") else 0
        self.n = 0
        self._last_pct = -1
        self._tag_file = ""
        self._msg = "正在分离分块"

    def __iter__(self):
        for idx, item in enumerate(self._iterable, 1):
            yield item
            self.n = idx
            self._report(idx)
        self._report(self.total)

    def _report(self, current):
        if self.total <= 0:
            return
        pct = 15 + int(current / self.total * 85)
        pct = max(15, min(100, pct))
        if pct == self._last_pct:
            return
        self._last_pct = pct
        _emit_progress(
            f"{self._msg} {current}/{self.total}",
            self._tag_file,
            "segment",
            current,
            self.total,
            percent=pct,
        )

    def update(self, n=1):
        self.n += n
        self._report(self.n)

    def set_description(self, *args, **kwargs):
        pass

    def set_postfix(self, *args, **kwargs):
        pass

    def close(self):
        pass

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()
        return False


class _UvrProgressScope:
    """在 with 块内把 mdxc_separator.tqdm 换成真实进度包装器，退出时还原。"""

    def __init__(self, file_tag=""):
        self._file_tag = file_tag
        self._module = None
        self._original = None

    def __enter__(self):
        try:
            from audio_separator.separator.architectures import mdxc_separator as _mx
            self._module = _mx
            self._original = getattr(_mx, "tqdm", None)
            if self._original is None:
                self._module = None
                return self

            # 必须先把外层作用域的 file_tag 取成局部变量：内层类的 self 是 tqdm 实例，
            # 写 self._file_tag 会去实例上找这个不存在的属性，直接 AttributeError。
            bound_tag = self._file_tag

            class _BoundTqdm(_SegmentProgressTqdm):
                def __init__(self, *args, **kwargs):
                    super().__init__(*args, **kwargs)
                    self._tag_file = bound_tag

            _BoundTqdm.__name__ = "tqdm"
            self._module.tqdm = _BoundTqdm
        except Exception as exc:
            logger.warning("无法挂载分离分块进度回调，将只显示模型加载/完成日志: %s", exc)
            self._module = None
        return self

    def __exit__(self, *args):
        if self._module is not None and self._original is not None:
            try:
                self._module.tqdm = self._original
            except Exception:
                pass
        return False


def _ensure_model(model_name):
    """统一模型下载入口：内置分离模型一律走 tools/check_download_models.py。

    这样断点续传、互斥锁、下载源策略只维护一套，audio-separator 只负责加载。
    """
    project_root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    if project_root not in sys.path:
        sys.path.insert(0, project_root)
    try:
        from tools.check_download_models import (
            UVR_MODELS_DEF,
            download_uvr_model,
            ensure_uvr_aux_files,
        )
    except Exception as exc:
        logger.warning("统一模型下载器不可用，跳过预检查: %s", exc)
        return

    key = None
    min_mb = 0
    for k, meta in UVR_MODELS_DEF.items():
        if meta.get("filename") == model_name:
            key = k
            min_mb = int(meta.get("min_mb", 0) or 0)
            break

    # audio-separator 的 load_model 会自己去 GitHub 拉模型清单和该模型的配置 yaml，这两步
    # 完全绕开了本项目的下载器（没有镜像、没有加速前缀）。GitHub 不可达的机器上，几百 MB
    # 权重早下好了，照样一点「分离」就报连接被拒。先把随包附带的小文件落到模型目录，
    # 让库里的 download_file_if_not_exists 一律命中本地。
    try:
        ensure_uvr_aux_files(key)
    except Exception as exc:
        logger.warning("分离附带配置就位失败，加载时可能退回联网下载: %s", exc)

    if key is None:
        # 非内置模型（用户自备），保持原行为
        return

    model_path = os.path.join(_MODEL_DIR, model_name)
    ready = os.path.exists(model_path) and (
        not min_mb or os.path.getsize(model_path) >= min_mb * 1024 * 1024
    )
    if ready:
        return

    _emit_progress(f"检查/下载分离模型 {model_name} ...")
    download_uvr_model(key)
    if not (
        os.path.exists(model_path)
        and (not min_mb or os.path.getsize(model_path) >= min_mb * 1024 * 1024)
    ):
        raise RuntimeError(f"分离模型不完整: {model_name}，请在「模型管理」重新下载")


def _model_dim_t(separator):
    """读取当前模型自带的分块尺寸 dim_t；读不到（非 RoFormer）返回 0。"""
    inst = getattr(separator, "model_instance", None)
    cfg = getattr(inst, "model_data_cfgdict", None) if inst is not None else None
    try:
        return int(cfg.inference.dim_t)
    except (AttributeError, TypeError, ValueError):
        return 0


def _sep_overlap_seconds():
    """返回目标重叠秒数（0 = 零重叠）；非法环境变量回退默认值。"""
    raw = os.environ.get(_SEP_OVERLAP_ENV)
    if raw is None or not str(raw).strip():
        return _DEFAULT_SEP_OVERLAP_SECONDS
    try:
        value = float(raw)
    except (TypeError, ValueError):
        value = float("nan")
    if not math.isfinite(value) or value < 0:
        logger.warning(
            "忽略非法 %s=%r，使用默认 %.1fs", _SEP_OVERLAP_ENV, raw, _DEFAULT_SEP_OVERLAP_SECONDS
        )
        return _DEFAULT_SEP_OVERLAP_SECONDS
    return value


def _apply_dim_t_policy(separator):
    """按宿主下发的比例**缩短** RoFormer 的分块（dim_t），并设置块间重叠。

    必须在 load_model 之后调用：默认 dim_t 来自模型自带 yaml，而宿主只知道内存、
    不知道模型，所以下发的是比例而非绝对值。MDXCSeparator.demix() 每次推理都会重读
    self.segment_size、self.override_model_segment_size 与 self.overlap，改实例字段
    即可生效。

    0.44.2 的 RoFormer 分支（architectures/mdxc_separator.py）是这样循环的：

        chunk_size = stft_hop_length * (dim_t - 1)
        step = min(overlap_seconds * sample_rate, chunk_size)   # overlap 名义是秒
        for i in range(0, samples, step):
            part = part.to(device); x = model(part.unsqueeze(0))[0]; x = x.cpu()
            result = overlap_add(result, x, ...)   # 在 CPU 上累加

    注意 overlap 在 0.44.2 里实际是「步进」而不是「重叠量」：旧代码令 overlap =
    chunk/sr，得到的正是零重叠。这里令 step = chunk - 2s（可用环境变量覆盖），相邻
    块重叠约 2s；Hamming 窗 + counter 归一化会把两块平滑加权拼接。0.47+ 改成「重叠
    窗口数」（读 yaml 的 num_overlap），语义完全不同，升级依赖时必须重写本段换算。

    实测（本机 M 系 12 核 + MPS + autocast，30 秒素材；旧调参数据）：

        dim_t 801 → 19.00s (1.58x)      dim_t 401 → 15.40s (1.95x), vs801 SI-SDR 25.3dB
        dim_t 601 → 16.09s (1.86x)      dim_t 129 → 10.52s (2.85x), vs801 SI-SDR 16.1dB
        dim_t 1201 → 33.52s (0.90x)     ← 放大是纯负收益

    两条结论：

    1) **只能缩小，不能放大。** 默认 dim_t=801 时 chunk 恰好 8s；放大到 1201 会让
       chunk 变大而 step 仍被 clamp 回 8s，相邻块重叠做冗余前向，实测慢 76%。
    2) **缩小 dim_t 是质量换速度，但不再按内存紧张静默降到 50%。** 50% 档
       （dim_t≈400，4s 块）在长曲上留下可测的 4s 周期接缝；宿主现固定下发 75%
       （dim_t≈600，6s 块），再用约 2s 重叠抹平接缝。直接跑脚本（未设环境变量）时
       保持模型默认 dim_t，同样应用重叠，不再回到旧的零重叠行为。

    另外：`use_autocast=True` 必须保留。它在 separator.py:1024 包裹 demix，实测关掉后
    19.25s → 27.62s（慢 43%）；而在此基础上再手动 `model.half()` 无额外收益（19.43s）。
    """
    def _env_int(name):
        try:
            return int(os.environ.get(name) or 0)
        except (TypeError, ValueError):
            return 0

    scale = _env_int("VOXRIL_SEP_DIM_T_SCALE")

    inst = getattr(separator, "model_instance", None)
    if inst is None or not hasattr(inst, "segment_size"):
        return None
    default = _model_dim_t(separator)
    if default <= 0:
        return None

    # ≤0 / ≥100 都表示沿用模型默认 dim_t；只有 1..99 才缩短，绝不放大。
    if scale <= 0 or scale >= 100:
        target = default
        scale_note = "模型默认"
    else:
        target = max(128, min(int(default * scale / 100), default))
        scale_note = f"{scale}% 档"
    if target < default:
        inst.segment_size = target
        inst.override_model_segment_size = True
    elif getattr(inst, "override_model_segment_size", False):
        # 之前被缩短过，恢复模型默认（例如环境变量变化后重新加载）。
        inst.override_model_segment_size = False

    try:
        cfg = inst.model_data_cfgdict
        hop = int(getattr(cfg.model, "stft_hop_length", 0) or cfg.audio.hop_length)
        sr = int(cfg.audio.sample_rate)
    except (AttributeError, TypeError, ValueError, ZeroDivisionError):
        return None
    chunk_samples = hop * max(target - 1, 1)
    chunk_sec = chunk_samples / float(sr)

    # 0.44.2 的 overlap 是「步进秒数」（float），0.47+ 是「重叠窗口数」（int）。
    # 只在当前 RoFormer 实例上按秒语义写 overlap，避免误伤其他架构。
    overlap_note = ""
    if getattr(inst, "is_roformer", False):
        target_overlap = _sep_overlap_seconds()
        # 至少留 1s 步进，避免超大环境变量把前向次数放大到不可接受。
        target_overlap = min(target_overlap, max(0.0, chunk_sec - 1.0))
        overlap_samples = int(round(target_overlap * sr))
        step_samples = max(1, chunk_samples - overlap_samples)
        # demix 里 desired_step = int(self.overlap * sample_rate)。用 (step+0.5)/sr
        # 抵消浮点截断，保证 int() 精确得到 step_samples。
        inst.overlap = (step_samples + 0.5) / float(sr)
        overlap_note = "，重叠 {:.2f}s，步进 {:.2f}s".format(
            (chunk_samples - step_samples) / float(sr), step_samples / float(sr)
        )
    else:
        # 0.44.2 的非 RoFormer MDXC 分支把 overlap 当整数 hop 除数，不能塞秒数。
        logger.warning("model_instance 非 RoFormer，跳过重叠设置（保持库默认）")

    _emit_progress(
        "分离分块：dim_t {} → {}（{}，块长 {:.2f}s{}）".format(
            default, target, scale_note, chunk_sec, overlap_note
        )
    )
    return default, target


def _audio_duration_seconds(path):
    """尽量准确地读输入时长；失败返回 None（后续跳过短音频适配，保持原行为）。"""
    try:
        import soundfile as sf
        info = sf.info(path)
        if info.samplerate > 0 and info.frames > 0:
            return info.frames / float(info.samplerate)
    except Exception:
        pass
    try:
        import librosa
        duration = float(librosa.get_duration(path=path))
        return duration if math.isfinite(duration) and duration > 0 else None
    except Exception as exc:
        logger.warning("无法读取音频时长，短音频分块适配跳过：%s", exc)
        return None


def _fit_short_audio_chunk(separator, duration_secs, file_tag=""):
    """音频短于一个 RoFormer 分块时，把 dim_t 收紧到使块长不超过音频长度。

    audio-separator 0.44.2 的 RoFormer demix 在 `chunk_size > 音频长度` 时会走
    `mix[:, -chunk_size:]` 分支，`start_idx` 变成负数并报 tensor shape mismatch。
    库本身对 <10s 素材有“自动降块”保护，但只在 `override_model_segment_size` 为
    False 时生效；本项目的 75% 策略会提前把它设为 True，从而绕过保护。

    这里在真正推理前按当前采样率/STFT hop 反推一个能容纳整段音频的 dim_t，并
    按同样的 2s 重叠策略重算 step。仅影响短于当前块长的素材；正常歌曲不会触发。
    """
    inst = getattr(separator, "model_instance", None)
    if inst is None or not hasattr(inst, "segment_size") or not duration_secs:
        return None
    try:
        cfg = inst.model_data_cfgdict
        hop = int(getattr(cfg.model, "stft_hop_length", 0) or cfg.audio.hop_length)
        sr = int(cfg.audio.sample_rate)
        current = int(
            inst.segment_size
            if getattr(inst, "override_model_segment_size", False)
            else cfg.inference.dim_t
        )
    except (AttributeError, TypeError, ValueError, ZeroDivisionError):
        return None
    if hop <= 0 or sr <= 0 or current <= 1:
        return None
    current_chunk_sec = hop * (current - 1) / float(sr)
    if duration_secs + 1e-6 >= current_chunk_sec:
        return None

    # chunk_samples = hop * (dim_t - 1) 必须 <= 音频采样数。
    fit_target = int(math.floor(duration_secs * sr / hop)) + 1
    fit_target = max(8, min(fit_target, current))
    if fit_target >= current:
        return None
    inst.segment_size = fit_target
    inst.override_model_segment_size = True
    chunk_samples = hop * (fit_target - 1)
    chunk_sec = chunk_samples / float(sr)

    overlap_note = ""
    if getattr(inst, "is_roformer", False):
        target_overlap = _sep_overlap_seconds()
        target_overlap = min(target_overlap, max(0.0, chunk_sec - 1.0))
        overlap_samples = int(round(target_overlap * sr))
        step_samples = max(1, chunk_samples - overlap_samples)
        inst.overlap = (step_samples + 0.5) / float(sr)
        overlap_note = "，重叠 {:.2f}s，步进 {:.2f}s".format(
            (chunk_samples - step_samples) / float(sr), step_samples / float(sr)
        )
    _emit_progress(
        "短音频分块适配：音频 {:.2f}s 短于块长 {:.2f}s，dim_t {} → {}（块长 {:.2f}s{}）".format(
            duration_secs, current_chunk_sec, current, fit_target, chunk_sec, overlap_note
        ),
        file_tag,
    )
    return fit_target


def _emit_timing(separator, output_files, t_load, t_sep, file_tag=""):
    """打印这次分离的分块数量、耗时与实时倍率。

    纯自动策略必须自带可观测性：没有这行数据就分不清时间究竟花在 MPS 前向、
    GPU↔CPU 往返还是模型加载上，也就无法验证调参是否真有效。所有异常一律吞掉——
    诊断信息绝不能影响正常分离。
    """
    try:
        wav = next((f for f in output_files if os.path.isfile(f)), None)
        if wav is None:
            return
        import soundfile as sf
        info = sf.info(wav)
        duration = info.frames / float(info.samplerate)
        if duration <= 0:
            return

        chunk_note = ""
        inst = getattr(separator, "model_instance", None)
        cfg = getattr(inst, "model_data_cfgdict", None) if inst is not None else None
        if cfg is not None:
            try:
                hop = int(getattr(cfg.model, "stft_hop_length", 0) or cfg.audio.hop_length)
                dim_t = int(
                    inst.segment_size
                    if getattr(inst, "override_model_segment_size", False)
                    else cfg.inference.dim_t
                )
                chunk_sec = hop * max(dim_t - 1, 1) / float(cfg.audio.sample_rate)
                if chunk_sec > 0:
                    # 0.44.2 的 inst.overlap 是步进秒数（float，step = chunk - 重叠）；
                    # 0.47+ 是整数「重叠窗口数」，不能按秒解读，走旧的块数估算。
                    step_sec = getattr(inst, "overlap", None)
                    if isinstance(step_sec, float) and 0 < step_sec < chunk_sec:
                        chunks = max(1, int(math.ceil((duration - chunk_sec) / step_sec)) + 1)
                        chunk_note = "，分块 {}×{:.1f}s（步进 {:.2f}s，重叠 {:.1f}s）".format(
                            chunks, chunk_sec, step_sec, chunk_sec - step_sec
                        )
                    else:
                        chunks = max(1, int(math.ceil(duration / chunk_sec)))
                        chunk_note = f"，分块 {chunks}×{chunk_sec:.1f}s"
            except (AttributeError, TypeError, ValueError, ZeroDivisionError):
                pass

        mem_note = ""
        try:
            import torch
            if torch.backends.mps.is_available():
                mem_note = f"，MPS 驻留 {torch.mps.current_allocated_memory() / 1048576:.0f}MB"
        except Exception:
            pass

        rate = duration / t_sep if t_sep > 0 else 0.0
        _emit_progress(
            "计时：加载 {:.1f}s，推理 {:.1f}s，音频 {:.0f}s{}，实时倍率 {:.1f}x{}".format(
                t_load, t_sep, duration, chunk_note, rate, mem_note
            ),
            file_tag,
        )
    except Exception:
        pass


def _get_separator(model_name=None):
    global _SEPARATOR
    
    target_model = model_name if model_name else _DEFAULT_MODEL
    
    # 如果已有实例且模型不一致，则销毁旧实例（TODO: 缓存多个模型？）
    if _SEPARATOR is not None:
        if getattr(_SEPARATOR, 'model_file_name', '') == target_model:
            # 复用实例时也要重算：可用内存可能已随其它任务起落而变化
            _apply_dim_t_policy(_SEPARATOR)
            return _SEPARATOR
        else:
            _SEPARATOR = None

    # 统一先由本项目下载器确保模型完整，避免 audio-separator 自行下载半成品
    _ensure_model(target_model)

    model_path = os.path.join(_MODEL_DIR, target_model)
    if not os.path.exists(model_path):
        _emit_progress(f"模型文件未找到，开始下载 {target_model}...")
    else:
        file_size_mb = os.path.getsize(model_path) / (1024 * 1024)
        _emit_progress(f"加载模型 {target_model} (约 {file_size_mb:.1f}MB)...")

    from audio_separator.separator import Separator
    _SEPARATOR = Separator(
        log_level=20,
        model_file_dir=_MODEL_DIR,
        output_dir=None,
        output_format="WAV",
        use_autocast=True,
    )
    _SEPARATOR.model_file_name = target_model # 记录当前加载的模型
    _emit_progress("模型加载中...")
    _SEPARATOR.load_model(target_model)
    _emit_progress(f"模型 {target_model} 加载完成")
    # 分块尺寸依赖模型自带的 dim_t，只能在加载完成后调整
    _apply_dim_t_policy(_SEPARATOR)
    return _SEPARATOR


def _rewrite_stems_common_gain(primary_path, secondary_path, primary_factor, secondary_factor):
    """把两条已写出的 stem 乘到同一比例，保留源曲相对电平且峰值 ≤0.9。

    audio-separator 会把 input / primary / secondary 各自 peak normalize（默认到 0.9）；
    这里按共同比例 c = min(g_primary, g_secondary) 重写：
        primary   × c / g_primary
        secondary × c / g_secondary
    写临时文件后原子替换；任一步失败都保留原文件并返回 False。
    返回 (ok, detail)。
    """
    try:
        import numpy as np
        import soundfile as sf
    except Exception as exc:  # 依赖缺失时只回退，不影响分离结果
        return False, f"依赖不可用: {exc}"

    tmp_primary = primary_path + ".gain.tmp.wav"
    tmp_secondary = secondary_path + ".gain.tmp.wav"
    p_data = s_data = None
    p_sr = s_sr = None
    p_sub = s_sub = None
    replaced_primary = replaced_secondary = False
    try:
        p_data, p_sr = sf.read(primary_path, always_2d=True, dtype="float32")
        s_data, s_sr = sf.read(secondary_path, always_2d=True, dtype="float32")
        if p_sr != s_sr:
            return False, f"采样率不一致: {p_sr} vs {s_sr}"
        p_new = p_data * float(primary_factor)
        s_new = s_data * float(secondary_factor)
        if not np.isfinite(p_new).all() or not np.isfinite(s_new).all():
            return False, "出现非有限值"
        # c = min(g_p, g_s) 保证两路都只会被缩小或持平，峰值理论上 ≤0.9；
        # 这里再守一道，异常输入（旧文件/异常模型）一律回退。
        peak = max(float(np.abs(p_new).max()), float(np.abs(s_new).max()))
        if peak > 0.9001:
            return False, f"峰值保护触发: {peak:.4f} > 0.9"
        p_sub = sf.info(primary_path).subtype or "PCM_16"
        s_sub = sf.info(secondary_path).subtype or "PCM_16"
        sf.write(tmp_primary, p_new, p_sr, subtype=p_sub, format="WAV")
        sf.write(tmp_secondary, s_new, s_sr, subtype=s_sub, format="WAV")
        os.replace(tmp_primary, primary_path)
        replaced_primary = True
        os.replace(tmp_secondary, secondary_path)
        replaced_secondary = True
        return True, "ok"
    except Exception as exc:
        logger.warning("stem 增益重写失败，回退原文件: %s", exc)
        # 仅当已经替换过某一路时，用刚读出的原数据恢复，避免半改状态。
        try:
            if replaced_primary and p_data is not None and p_sr is not None:
                sf.write(primary_path, p_data, p_sr, subtype=p_sub or "PCM_16", format="WAV")
            if replaced_secondary and s_data is not None and s_sr is not None:
                sf.write(secondary_path, s_data, s_sr, subtype=s_sub or "PCM_16", format="WAV")
        except Exception:
            logger.error("stem 增益重写回退失败，需人工检查: %s / %s", primary_path, secondary_path)
        return False, str(exc)
    finally:
        for tmp in (tmp_primary, tmp_secondary):
            try:
                if os.path.exists(tmp):
                    os.remove(tmp)
            except OSError:
                pass


def separate(input_path, vocal_dir, instrumental_dir, format="wav", file_tag="", model_name=None):
    t_start = time.time()
    basename = os.path.splitext(os.path.basename(input_path))[0]
    logger.info(f"vocal_sep: input={input_path}, model={model_name}")

    try:
        t_load0 = time.time()
        _emit_progress("准备分离模型...", file_tag, "phase", 0, 0, percent=3)
        separator = _get_separator(model_name)
        t_load = time.time() - t_load0
        _emit_progress("分离模型已就绪", file_tag, "phase", 0, 0, percent=10)

        os.makedirs(vocal_dir, exist_ok=True)
        os.makedirs(instrumental_dir, exist_ok=True)

        out_dir = tempfile.mkdtemp()

        _emit_progress("开始分离...", file_tag)
        separator.output_dir = out_dir
        if hasattr(separator, 'model_instance') and separator.model_instance:
            separator.model_instance.output_dir = out_dir
        # 固定 75% 块长 5.99s：5s/4s 这类短素材会超过音频长度，必须先按实际时长收紧
        # dim_t，否则 audio-separator 的尾块分支会 shape mismatch（库自带 <10s 保护
        # 被 override_model_segment_size=True 绕过）。
        duration_secs = _audio_duration_seconds(input_path)
        if duration_secs is not None:
            _fit_short_audio_chunk(separator, duration_secs, file_tag)
        _emit_progress("正在处理音频 (BS-RoFormer MPS 加速)...", file_tag, "phase", 0, 0, percent=15)

        # 记录 audio-separator 对 input / primary / secondary 的 peak-normalize 增益。
        # 单目标 RoFormer 的 separate() 里前 3 次 normalize 依次就是这三路；之后写文件
        # 时的 normalize 是空操作，不再记录。挂载失败不影响分离，只是跳过增益保留。
        _normalize_events = []
        _restore_normalize = None
        try:
            from audio_separator.separator.uvr_lib_v5 import spec_utils as _spec_utils
            _orig_normalize = _spec_utils.normalize

            def _recording_normalize(wave, *args, **kwargs):
                import numpy as _np
                before = float(_np.abs(wave).max()) if getattr(wave, "size", 0) else 0.0
                out = _orig_normalize(wave, *args, **kwargs)
                after = float(_np.abs(out).max()) if getattr(out, "size", 0) else 0.0
                if len(_normalize_events) < 3:
                    _normalize_events.append({
                        "in_peak": before,
                        "out_peak": after,
                        "gain": (after / before) if before > 1e-12 else 1.0,
                    })
                return out

            _spec_utils.normalize = _recording_normalize

            def _restore_normalize():
                _spec_utils.normalize = _orig_normalize
        except Exception as exc:
            logger.warning("无法挂载 stem 归一化记录器，本次跳过增益保留: %s", exc)

        t_sep0 = time.time()
        try:
            with _UvrProgressScope(file_tag):
                separator.separate(input_path)
        finally:
            if _restore_normalize is not None:
                _restore_normalize()
        t_sep = time.time() - t_sep0
        _emit_progress("分离完成，查找输出文件...", file_tag)

        found = []
        for fname in os.listdir(out_dir):
            fp = os.path.join(out_dir, fname)
            if not os.path.isfile(fp):
                continue
            ext = os.path.splitext(fname)[1].lower()
            if ext in ['.wav', '.flac', '.mp3', '.ogg', '.m4a', '.aac']:
                found.append(fp)

        found.sort()
        _emit_timing(separator, found, t_load, t_sep, file_tag)

        # ── stem 增益保留 ──────────────────────────────────────────────────
        # audio-separator 对 input、primary、secondary 各自 peak normalize（默认 0.9）。
        # 对单目标 RoFormer（本模型 target_instrument=Vocals，secondary 为残差）来说，
        # 前 3 次 normalize 依次就是 input → primary → secondary。记录实际增益后把两条
        # stem 乘到共同比例 c=min(g_primary, g_secondary)：两路相对电平与源曲一致，
        # 峰值仍 ≤0.9；source_gain=1/(c*input_gain) 用于还原原曲绝对电平/追溯。
        # 真实 stem 名称从 model_instance.primary_stem_name / secondary_stem_name 读取，
        # 不假设 primary 一定是 vocals。事件不足、模型非单目标或重写失败时保留原文件。
        gain_info = {
            "input": None,
            "primary": None,
            "secondary": None,
            "common": None,
            "primary_factor": None,
            "secondary_factor": None,
            "source_gain": None,
            "rewritten": False,
        }
        model_instance = getattr(separator, "model_instance", None)
        primary_name = str(getattr(model_instance, "primary_stem_name", "") or "")
        secondary_name = str(getattr(model_instance, "secondary_stem_name", "") or "")

        def _norm_stem_name(value):
            return "".join(ch for ch in value.lower() if ch.isalnum())

        # 默认文件名格式：<base>_(<stem>)_<model>.wav。优先用 `_(stem)_` 边界匹配，
        # 避免模型名/歌名恰好含 "vocals" 时把另一路误认成 primary；自定义命名等
        # 场景再退回包含匹配。这样 primary/secondary 到输出文件的映射只依赖模型
        # 自己声明的 stem 名称，不写死顺序或文件名关键字。
        def _match_role_files(use_stem_marker):
            matched = {}
            for candidate in found:
                fname = os.path.basename(candidate)
                low = fname.lower()
                norm = _norm_stem_name(fname)
                for role, raw_name in (("primary", primary_name), ("secondary", secondary_name)):
                    if role in matched or not raw_name:
                        continue
                    if use_stem_marker:
                        if f"_({raw_name})_".lower() in low:
                            matched[role] = candidate
                    else:
                        key = _norm_stem_name(raw_name)
                        if key and key in norm:
                            matched[role] = candidate
            return matched

        role_files = _match_role_files(True)
        if len(role_files) < 2:
            role_files = _match_role_files(False)

        gains_ready = (
            len(_normalize_events) >= 3
            and bool(primary_name)
            and bool(secondary_name)
            and bool(getattr(model_instance, "is_primary_stem_main_target", False))
        )
        if gains_ready:
            g_input = float(_normalize_events[0]["gain"])
            g_primary = float(_normalize_events[1]["gain"])
            g_secondary = float(_normalize_events[2]["gain"])
            if g_input > 1e-12 and g_primary > 1e-12 and g_secondary > 1e-12:
                common = min(g_primary, g_secondary)
                primary_factor = common / g_primary
                secondary_factor = common / g_secondary
                source_gain = 1.0 / (common * g_input)
                gain_info.update({
                    "input": g_input,
                    "primary": g_primary,
                    "secondary": g_secondary,
                    "common": common,
                    "primary_factor": primary_factor,
                    "secondary_factor": secondary_factor,
                    "source_gain": source_gain,
                })

                if len(role_files) == 2:
                    if abs(primary_factor - 1.0) < 1e-9 and abs(secondary_factor - 1.0) < 1e-9:
                        _emit_progress(
                            "stem 增益：两路归一化增益一致，无需重写；source_gain={:.4f}".format(source_gain),
                            file_tag,
                        )
                    else:
                        ok, detail = _rewrite_stems_common_gain(
                            role_files["primary"],
                            role_files["secondary"],
                            primary_factor,
                            secondary_factor,
                        )
                        gain_info["rewritten"] = bool(ok)
                        if ok:
                            _emit_progress(
                                "stem 增益已保留：input={:.4f} primary={:.4f} secondary={:.4f}，"
                                "common={:.4f}；重写 primary×{:.4f} secondary×{:.4f}；"
                                "source_gain={:.4f}".format(
                                    g_input, g_primary, g_secondary, common,
                                    primary_factor, secondary_factor, source_gain,
                                ),
                                file_tag,
                            )
                        else:
                            _emit_progress(
                                "stem 增益重写失败（{}），保留原始 stem；source_gain={:.4f}".format(
                                    detail, source_gain
                                ),
                                file_tag,
                            )
                else:
                    _emit_progress(
                        "stem 增益保留跳过：未能把 primary/secondary stem 映射到输出文件；保留原始 stem",
                        file_tag,
                    )
            else:
                _emit_progress("stem 增益保留跳过：normalize gain 非正；保留原始 stem", file_tag)
        else:
            _emit_progress(
                "stem 增益保留跳过：未捕获到 input/primary/secondary 三次归一化（或模型非单目标）；保留原始 stem",
                file_tag,
            )

        vocal_path = ""
        instrumental_path = ""

        # 先按模型声明的 stem 名称决定 primary/secondary 各归入 vocals 还是
        # instrumental；只有角色不可判定时才退回文件名关键字（旧行为）。
        def _stem_kind(stem_name):
            low = stem_name.lower()
            if (
                "instrumental" in low
                or "inst" in low
                or "other" in low
                or "no_vocals" in low
                or "no vocals" in low
            ):
                return "instrumental"
            if "voc" in low:
                return "vocal"
            return None

        role_kind = {}
        if len(role_files) == 2:
            primary_kind = _stem_kind(primary_name)
            secondary_kind = _stem_kind(secondary_name)
            if primary_kind and secondary_kind and primary_kind != secondary_kind:
                role_kind[role_files["primary"]] = primary_kind
                role_kind[role_files["secondary"]] = secondary_kind

        for src in found:
            kind = role_kind.get(src)
            if kind == "vocal":
                dst = os.path.join(vocal_dir, f"vocal_{basename}.{format}")
                shutil.move(src, dst)
                vocal_path = dst
                continue
            if kind == "instrumental":
                dst = os.path.join(instrumental_dir, f"instrument_{basename}.{format}")
                shutil.move(src, dst)
                instrumental_path = dst
                continue

            fname = os.path.basename(src)
            fn_lower = fname.lower()

            if "vocals" in fn_lower or "voc" in fn_lower:
                dst = os.path.join(vocal_dir, f"vocal_{basename}.{format}")
                shutil.move(src, dst)
                vocal_path = dst
            elif "instrumental" in fn_lower or "inst" in fn_lower or "other" in fn_lower:
                dst = os.path.join(instrumental_dir, f"instrument_{basename}.{format}")
                shutil.move(src, dst)
                instrumental_path = dst
            elif "no_vocals" in fn_lower:
                dst = os.path.join(instrumental_dir, f"instrument_{basename}.{format}")
                shutil.move(src, dst)
                instrumental_path = dst

        # Scan remaining files in out_dir — files the loop didn't match
        def _scan_remaining():
            items = []
            for fname in os.listdir(out_dir):
                fp = os.path.join(out_dir, fname)
                if not os.path.isfile(fp):
                    continue
                ext = os.path.splitext(fname)[1].lower()
                if ext in ['.wav', '.flac', '.mp3', '.ogg', '.m4a', '.aac']:
                    items.append(fp)
            items.sort()
            return items

        remaining = _scan_remaining()
        if not vocal_path and remaining:
            dst = os.path.join(vocal_dir, f"vocal_{basename}.{format}")
            shutil.move(remaining[0], dst)
            vocal_path = dst

        remaining = _scan_remaining()
        if not instrumental_path and remaining:
            dst = os.path.join(instrumental_dir, f"instrument_{basename}.{format}")
            shutil.move(remaining[-1], dst)
            instrumental_path = dst

        shutil.rmtree(out_dir, ignore_errors=True)

        elapsed = time.time() - t_start
        complete = bool(vocal_path) and bool(instrumental_path)
        if complete:
            _emit_progress(f"分离完成 ({elapsed:.1f}s)", file_tag)
            logger.info(f"vocal_sep: done in {elapsed:.1f}s")
        else:
            _emit_progress(f"分离未生成完整输出 ({elapsed:.1f}s)", file_tag)
            logger.warning(
                "vocal_sep: incomplete output (%ss): vocal=%s instrumental=%s",
                elapsed, vocal_path, instrumental_path,
            )
        logger.info("vocal_sep: gain=%s", gain_info)

        return {
            "ok": complete,
            "vocal_path": vocal_path,
            "instrumental_path": instrumental_path,
            "message": (
                f"分离完成 ({elapsed:.1f}s)\nvocal: {vocal_path}\ninstrumental: {instrumental_path}"
                if complete
                else f"分离未生成完整输出 ({elapsed:.1f}s)\nvocal: {vocal_path or '(空)'}\ninstrumental: {instrumental_path or '(空)'}"
            ),
            # 新增字段（不破坏旧键）：stem 归一化增益、共同比例与还原原曲的 source_gain
            "gain": gain_info,
            "source_gain": gain_info["source_gain"],
        }

    except Exception as e:
        import traceback
        logger.error(f"vocal_sep: {traceback.format_exc()}")
        return {
            "ok": False,
            "vocal_path": "",
            "instrumental_path": "",
            "message": f"分离失败: {e}",
        }
    finally:
        # 主动释放 MPS 显存，避免后续任务（如声音转换）发生 OOM
        try:
            import torch
            if torch.backends.mps.is_available():
                torch.mps.empty_cache()
        except Exception:
            pass


def separate_batch(input_dir, vocal_dir, instrumental_dir, format="wav", model_name=None):
    results = []
    audio_exts = {".wav", ".mp3", ".flac", ".ogg", ".m4a", ".aac", ".opus"}

    files = sorted([
        f for f in os.listdir(input_dir)
        if os.path.splitext(f)[1].lower() in audio_exts
    ])

    total_files = len(files)
    for idx, f in enumerate(files):
        file_tag = f"[{idx+1}/{total_files}]"
        _emit_progress(f"开始分离: {f}", file_tag, "file", idx + 1, total_files)
        input_path = os.path.join(input_dir, f)
        result = separate(input_path, vocal_dir, instrumental_dir, format, file_tag=file_tag, model_name=model_name)
        results.append(result)
        status = "完成" if result.get("ok") else "失败"
        _emit_progress(f"分离{status}: {f}", file_tag, "file", idx + 1, total_files)

    return results
