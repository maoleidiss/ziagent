import { useState } from "react"
import { createRoot } from "react-dom/client"
import {
  ActivityIcon, CircleAlertIcon, CircleCheckIcon, CircleDashedIcon,
  FileTextIcon, FolderOpenIcon, LoaderCircleIcon, TerminalIcon,
} from "lucide-react"
import {
  Trace, TraceCollapsible, TraceCollapsibleContent, TraceCollapsibleTrigger,
  TraceDescription, TraceIcon, TraceLine, TraceTitle,
} from "./trace"

const examples = {
  research: {
    summary: "运行活动",
    description: "3 项已完成",
    steps: [
      { icon: FolderOpenIcon, title: "读取工作台设计资料", description: "0.4 秒" },
      { icon: TerminalIcon, title: "生成 Office 预览", description: "1.2 秒", output: "已生成 2 页，预览版本 2。", preview: "terminal", link: "查看终端输出" },
      { icon: FileTextIcon, title: "交付桌面工作台设计", description: "DOCX", output: "桌面工作台设计.docx · 第 2 版", preview: "office", link: "查看 Office 预览" },
    ],
  },
  running: {
    summary: "正在核对资源预览",
    description: "1 / 3",
    steps: [
      { icon: CircleCheckIcon, title: "检查浏览器资料", description: "已完成", output: "已准备 Tauri 和 Flutter 官方文档摘要。", preview: "browser", link: "查看网页资料" },
      { icon: LoaderCircleIcon, title: "渲染新的 Office 样张", description: "进行中", status: "running" },
      { icon: CircleDashedIcon, title: "核对文本展开状态", description: "等待中", status: "pending" },
    ],
  },
  error: {
    summary: "预览更新中断",
    description: "1 项失败",
    steps: [
      { icon: CircleCheckIcon, title: "读取已保存的文档", description: "已完成" },
      { icon: CircleAlertIcon, title: "Office 转换器不可用", description: "失败", status: "error", output: "已保留上一版预览。打开资源面板后可重试。", preview: "office", link: "查看保留的预览" },
    ],
  },
  recovered: {
    summary: "预览更新已恢复",
    description: "重试成功",
    steps: [
      { icon: CircleCheckIcon, title: "生成新的 Office 预览", description: "已完成", output: "预览区已显示新版本。", preview: "office", link: "查看新版本" },
    ],
  },
}

function Line({ item }) {
  const Icon = item.icon
  return (
    <TraceLine status={item.status}>
      <TraceIcon><Icon /></TraceIcon>
      <TraceTitle>{item.title}</TraceTitle>
      <TraceDescription>{item.description}</TraceDescription>
    </TraceLine>
  )
}

function Activity({ variant, expanded }) {
  const example = examples[variant]
  const [groupOpen, setGroupOpen] = useRetainedState(expanded, "group", true)
  return (
    <Trace>
      <TraceCollapsible className="trace-group" open={groupOpen} onOpenChange={setGroupOpen}>
        <TraceCollapsibleTrigger>
          <Line item={{ title: example.summary, description: example.description, icon: ActivityIcon }} />
        </TraceCollapsibleTrigger>
        <TraceCollapsibleContent>
          <Trace aria-label="活动步骤">
            {example.steps.map((item) => <Step key={item.title} item={item} expanded={expanded} />)}
          </Trace>
        </TraceCollapsibleContent>
      </TraceCollapsible>
    </Trace>
  )
}

function useRetainedState(retained, key, fallback) {
  const [value, setValue] = useState(() => retained[key] ?? fallback)
  return [value, (next) => {
    retained[key] = next
    setValue(next)
  }]
}

function Step({ item, expanded }) {
  const [open, setOpen] = useRetainedState(expanded, item.title, false)
  if (!item.output) return <Line item={item} />
  return (
    <TraceCollapsible open={open} onOpenChange={setOpen}>
      <TraceCollapsibleTrigger><Line item={item} /></TraceCollapsibleTrigger>
      <TraceCollapsibleContent>
        <div className="trace-output">
          <p>{item.output}</p>
          <button className="tool-button" type="button" data-preview={item.preview}>{item.link}</button>
        </div>
      </TraceCollapsibleContent>
    </TraceCollapsible>
  )
}

window.ZiTrace = {
  mount(host, variant, expanded) {
    const root = createRoot(host)
    root.render(<Activity variant={variant} expanded={expanded} />)
    return () => root.unmount()
  },
}
