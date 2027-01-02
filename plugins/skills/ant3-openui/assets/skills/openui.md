---
name: openui
description: Compose live interactive OpenUI IntelligentUI cards, charts, tables, forms, stateful calculators, and SVG diagrams in Workshop replies.
---
Use the `components` resource (`skill_load({"name":"openui","resource":"components"})`) if you need SVG drawing primitives, `Play` components, or the full `@functions` reference.

## Exact High-Frequency Component Signatures (STRICT Positional Arguments)
Never invent arguments, never swap positions, and never pass objects where a string/array is required:
- **Layout**:
  - `Col(children: Node[], gap?: number, align?: "start" | "center" | "end" | "stretch")`
  - `Row(children: Node[], gap?: number, align?: "start" | "center" | "end" | "stretch", justify?: "start" | "center" | "end" | "between", wrap?: boolean)`
  - `Grid(children: Node[], columns?: number, minWidth?: number, gap?: number)`
  - `Card(children: Node[], tone?: "default" | "soft" | "outline", padding?: number, gap?: number)`
  - `Box(children: Node[], width?: Length, height?: Length, padding?: number, background?: Color, radius?: Radius)`
  - `Spacer()` | `Divider()`
- **Text & Facts**:
  - `Title(text: string, size?: "sm" | "md" | "lg" | "xl" | "2xl", color?: Color)`
  - `Text(text: string | Node[], size?: "xs" | "sm" | "md" | "lg", color?: Color, weight?: "normal" | "medium" | "semibold" | "bold", italic?: boolean, strike?: boolean)`
  - `Caption(text: string, color?: Color)`
  - `Badge(text: string, color?: Color, icon?: string)`
  - `Markdown(text: string)` | `Quote(text: string, cite?: string)`
- **Charts & Tables (PAY CLOSE ATTENTION TO DIFFERENCES)**:
  - `Chart(type: "bar" | "line" | "area" | "pie" | "donut" | "scatter", data: Record<string, string | number>[], x?: string, series?: string[], format?: "number" | "percent", stacked?: boolean, height?: number)`
    - **CRITICAL**: `x` is a **plain field-name string** (e.g. `"hour"`). `series` is a **plain string array** (e.g. `["count"]`). **NEVER pass `{key, label}` objects to `Chart`!** Put chart titles in an outer `Title(...)`.
  - `Table(columns: {key: string, label: string, align?: "left" | "center" | "right", format?: string}[], rows: Record<string, any>[], compact?: boolean)`
- **Inputs & Forms**:
  - `Form(children: Node[])`
  - `Input($val, label?: string, type?: "text" | "number", placeholder?: string, rules?: {required?: boolean, min?: number, max?: number})`
  - `TextArea($val, label?: string, placeholder?: string, rows?: number, rules?: {required?: boolean})`
  - `RadioGroup($val, options: string[], label?: string, variant?: "list" | "pills" | "cards", rules?: {required?: boolean})`
  - `SegmentedControl($val, options: string[], block?: boolean)` *(NO `label` arg — put `Caption(...)` above if needed)*
  - `Select($val, options: string[], label?: string, placeholder?: string)`
  - `Slider($val, min: number, max: number, step?: number, label?: string)`
  - `Checkbox($val, label: string)`
  - `Button(label: string, action: Action, variant?: "solid" | "outline" | "ghost", color?: Color, size?: "sm" | "md" | "lg", icon?: string, disabled?: boolean)`
  - `IconButton(icon: string, action: Action, label: string, variant?: "ghost" | "outline" | "solid", size?: "sm" | "md", disabled?: boolean)`

## Core Design & State Rules
1. **Compose like a page**: Start with `Title`, a short `Text`/`Caption`, then a clean mix of `Chart`, `Table`, `Card`, `Badge`, `Form`, or `Svg`.
2. **3-tier spacing**: inner (`gap 1-2`, 4–8px) for title + subtitle/tags; group (`gap 3-4`, 12–16px) inside a `Card` or grid cell; section (24px) between top-level blocks. Leave `gap` unset on `root = Col([...])` and `Card([...])`.
3. **Interactive state with `$variables`**: Declare any `$var = literal` state variables (literals only). Compute locally with `@Set`, `@Each`, `@Toggle`, `@Includes`, `@Clamp`, `@Default`, `@Format`, `@Percent`, `@Plural`, `@Sum`, `@Count`, and `cond ? a : b` (no `@If`).
4. **When to use `@ToAssistant`**: Only for actions the page cannot compute locally (submitting a `Form` or starting a new request).
   - **Ant³ Background Task Dispatch**: Bind `$title` and `$instructions` in a `Form` and use `@ToAssistant("ant3.dispatch_background_task", {title: $title, instructions: $instructions})`.
5. **Images**: Use `Image` only with URLs provided by the user or a tool in this conversation — never fabricate URLs.

## High-Frequency Examples
### Example 1: Interactive Chart + State
```openui
$metric = "DAU"
root = Col([
  Row([Title("季度趋势对比", "md"), Spacer(), SegmentedControl($metric, ["DAU", "收入"])]),
  Chart("bar", rows, "quarter", [$metric])
])
rows = [{quarter: "Q1", DAU: 120, 收入: 45}, {quarter: "Q2", DAU: 165, 收入: 68}, {quarter: "Q3", DAU: 210, 收入: 92}]
```

### Example 2: Ant³ Background Task Confirmation Form
```openui
$title = "调研 2026 年行业趋势"
$instructions = "整理公开数据、代表案例与商业化进展，区分统计口径并注明来源。"
$depth = "深度调研"
root = Col([form])
form = Form([
  Title("确认调研范围", "md"),
  Input($title, "任务标题"),
  TextArea($instructions, "调研目标与交付要求"),
  SegmentedControl($depth, ["快速概览", "深度调研"]),
  Button("确认并转入后台", @ToAssistant("ant3.dispatch_background_task", {title: $title, instructions: $instructions, depth: $depth}))
])
```
