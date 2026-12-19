"""在正式 Terminal 中验证成熟库与命令的真实产物，不注册展示工具。"""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

from docx import Document
from openpyxl import Workbook, load_workbook
from pptx import Presentation
import pymupdf
from PIL import Image

root = Path(sys.argv[1])
cap_home = os.environ.get("ZIAGENT_CAPABILITIES_HOME")
if cap_home:
    cap_dir = Path(cap_home).expanduser()
else:
    zi_home = Path(os.environ.get("ZIAGENT_HOME", "")).expanduser() if os.environ.get("ZIAGENT_HOME") else (Path.home() / ".ziagent")
    cap_dir = zi_home / "capabilities"
catalog = json.loads((cap_dir / "active.json").read_text(encoding="utf-8"))
doc = Document()
doc.add_heading("ZiAgent 实际能力验证", 0)
doc.add_paragraph("通过同一 Runtime 的 Terminal 创建并重新读取。")
doc.save(root / "actual.docx")
assert "ZiAgent" in Document(root / "actual.docx").paragraphs[0].text

workbook = Workbook()
sheet = workbook.active
sheet["A1"], sheet["A2"], sheet["A3"] = "实际数值", 17, 25
sheet["B1"], sheet["B2"] = "公式", "=SUM(A2:A3)"
workbook.save(root / "actual.xlsx")
assert load_workbook(root / "actual.xlsx").active["B2"].value == "=SUM(A2:A3)"

presentation = Presentation()
slide = presentation.slides.add_slide(presentation.slide_layouts[0])
slide.shapes.title.text = "ZiAgent 实际工具结果"
slide.placeholders[1].text = "可编辑 PPTX；本检查只验结构，不宣称已渲染幻灯片。"
presentation.save(root / "actual.pptx")
assert len(Presentation(root / "actual.pptx").slides) == 1

pdf = pymupdf.open()
page = pdf.new_page(width=595, height=320)
page.insert_text((40, 70), "ZiAgent - actual capability result", fontsize=22)
page.insert_text((40, 120), "文档、表格、幻灯片、图片和音视频共用同一执行通路。", fontname="china-s", fontsize=14)
page.insert_text((40, 160), "DOCX / XLSX / PPTX: saved and reopened. PDF: rendered.", fontsize=12)
pdf.save(root / "actual.pdf")
pdf.close()
with pymupdf.open(root / "actual.pdf") as reopened:
    assert "ZiAgent" in reopened[0].get_text()
    reopened[0].get_pixmap(matrix=pymupdf.Matrix(1.5, 1.5)).save(root / "actual.pdf.png")
with Image.open(root / "actual.pdf.png") as image:
    image.resize((446, 240)).save(root / "actual-thumbnail.png")
with Image.open(root / "actual-thumbnail.png") as image:
    assert image.size == (446, 240)

ffmpeg = catalog["components"]["ffmpeg"]["path"]
ffprobe = catalog["components"]["ffprobe"]["path"]
target = root / "actual.mp4"
subprocess.run([ffmpeg, "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "color=c=0xd47755:s=160x96:r=10", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=24000", "-t", "0.5", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", str(target)], check=True, timeout=20)
metadata = json.loads(subprocess.check_output([ffprobe, "-v", "error", "-show_streams", "-show_format", "-of", "json", str(target)], timeout=10))
assert {s["codec_type"] for s in metadata["streams"]} == {"video", "audio"}
subprocess.run([ffmpeg, "-nostdin", "-v", "error", "-i", str(target), "-f", "null", "-"], check=True, timeout=15)

print(json.dumps({"status": "verified", "files": [{"path": str(path), "bytes": path.stat().st_size, "sha256": hashlib.sha256(path.read_bytes()).hexdigest()} for path in root.glob("actual*")], "pdf_rendered": True, "office_layout_rendered": False, "spreadsheet_recalculated": False, "video_audio_decoded": True}, ensure_ascii=False))
