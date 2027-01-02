# OpenUI IntelligentUI Component & Function Reference

Root component: `Col`

## Layout

- `Col(children: Node[], gap?: number, align?: "start" | "center" | "end" | "stretch")` — Vertical layout. Without gap it spaces blocks like an article.
- `Row(children: Node[], gap?: number, align?: "start" | "center" | "end" | "stretch", justify?: "start" | "center" | "end" | "between", wrap?: boolean)` — Horizontal layout; items are vertically centered.
- `Box(children?: Node[], direction?: "row" | "col", gap?: number, padding?: number, background?: Color, radius?: Radius, border?: boolean, width?: Length, height?: Length, flex?: number, align?: "start" | "center" | "end" | "stretch", justify?: "start" | "center" | "end" | "between", wrap?: boolean)` — Flex container, a column by default. radius also clips the content.
- `Grid(children: Node[], columns?: number, minChildWidth?: number, gap?: number)` — Equal columns, 1 to 12 (default 2). With minChildWidth (px), columns drop on narrow screens.
- `Card(children: Node[], variant?: "outline" | "soft", gap?: number, padding?: number)` — Panel with a border; soft is a filled panel for summaries.
- `Carousel(children: Node[], itemWidth?: number, gap?: number)` — Horizontal row that scrolls and snaps, each child an item itemWidth px wide (default 240): photos, cards, options, days.
- `Popover(trigger: string | Node[], content: string | Node[])` — Shows content in a small panel when the trigger is clicked: a definition, a source, details behind an Icon("info", "sm"). The trigger is text or an Icon, never a Button: it is a button already.
- `Divider()` — A thin horizontal rule between blocks.
- `Spacer()` — Fills the free space in a Row.

- gap and padding count 4px steps. Length is px or a CSS length like "50%". Radius is "sm", "md", "lg", "xl", "full" or px.
- Color is "ink", "muted", "faint", "surface", "info", "success", "warning", "danger", "purple", "pink", "chart1" to "chart6", or a CSS color. As a background, status colors are soft tints.

## Text

- `Title(text: string, size?: "sm" | "md" | "lg" | "xl" | "2xl" | "3xl", color?: Color)` — Heading; md for a card title, lg for a section, 2xl for a big number.
- `Text(text: string | Node[], size?: "xs" | "sm" | "md" | "lg", color?: Color, weight?: "normal" | "medium" | "semibold", italic?: boolean, lineThrough?: boolean, tabularNums?: boolean, maxLines?: number)` — Paragraph; supports **bold**, *italic*, `code` and [links](https://…). text may be a list mixing strings and inline components: [Icon("clock", "sm"), " 25 min · ", Badge("Easy")].
- `Caption(text: string, color?: Color)` — Small secondary text.
- `Label(text: string)` — Field or group label.
- `Badge(text: string, color?: "neutral" | "info" | "success" | "warning" | "danger" | "purple" | "pink", icon?: string)` — Pill tag; icon is an optional leading lucide name.
- `Link(text: string, url: string)` — Opens an http(s) URL in a new tab.
- `List(items: (string | ListItem)[], marker?: "bullet" | "number" | "none", timeline?: boolean)` — timeline joins the markers with a line.
- `ListItem(title: string, description?: string, marker?: string, children?: Node[])` — marker replaces the bullet or number, e.g. a time or an emoji.
- `Markdown(text: string)` — Prose with headings, lists, quotes, code and tables.
- `Quote(text: string, cite?: string)` — A quotation or a callout with a side rule; cite names the source.
- `Code(code: string, language?: string)` — Code block with a copy button.
- `Math(tex: string, inline?: boolean)` — LaTeX formula, e.g. Math("E = mc^2"); inline true to sit in a Text list.

## Inputs

- `Button(label: string, action?: ActionExpression, variant?: "solid" | "outline" | "soft" | "ghost", color?: "primary" | "danger" | "success", size?: "sm" | "md" | "lg", icon?: string, disabled?: boolean, block?: boolean)` — icon is a lucide name. Without an action it sends its label to the assistant.
- `IconButton(icon: string, action?: ActionExpression, label?: string, variant?: "outline" | "ghost" | "solid")` — Round icon-only button; label is read aloud. Needs an action.
- `Pressable(children: Node[], action?: ActionExpression, selected?: boolean, padding?: number, background?: Color, radius?: Radius)` — Makes any content clickable, such as a tile or a swatch. Needs an action.
- `Input(value: $binding<string | number>, label?: string, type?: "text" | "number", placeholder?: string, rules?: Rules)` — Text or number field; a number field stores numbers, and null when emptied.
- `TextArea(value: $binding<string>, label?: string, placeholder?: string, rows?: number, rules?: Rules)` — Multi-line text field; rows is 2 to 20 (default 3).
- `Select(value: $binding<string>, options: (string | {value: string, label: string})[], label?: string, placeholder?: string, rules?: Rules)` — Dropdown, for long option lists.
- `SegmentedControl(value: $binding<string>, options: (string | {value: string, label: string})[], block?: boolean)` — 2 to 4 short choices in a row.
- `Slider(value: $binding<number>, min: number, max: number, step?: number, label?: string, unit?: string, marks?: {value: number, label: string}[])` — Shows label and value; unit like "%" or "$" formats the value.
- `Checkbox(checked: $binding<boolean>, label: string, lineThrough?: boolean, rules?: Rules)` — lineThrough strikes the label when checked, for to-do lists. rules takes only required.
- `RadioGroup(value: $binding<string>, options: (string | {value: string, label: string, description?: string})[], label?: string, variant?: "list" | "pills" | "cards", rules?: Rules)` — pills for short choices; cards for choices that need a description line.
- `DatePicker(value: $binding<string>, label?: string, min?: string, max?: string, rules?: Rules)` — Dates, min and max are "YYYY-MM-DD". rules takes only required.
- `Timer(seconds: $binding<number>, label?: string)` — Countdown with start, pause and reset. It counts the bound seconds down to 0, so other statements can react, e.g. $left == 0.
- `Form(children: Node[])` — Groups fields; their values go with any @ToAssistant inside, once every field's rules pass.

- An input's first argument is its value, usually a $variable that other statements read.
- Every input either changes something shown on the page, or sits in a Form whose submit Button sends a short first-person @ToAssistant ("Help me choose a bike"); the form values go with it. No dead inputs.
- In a Form, a field's last argument rules is checked before the form sends, and an error shows under the field. Rules is {required?, min?, max?, minLength?, maxLength?, email?, url?, numeric?, pattern?}: Input($email, "Email", "text", null, {required: true, email: true}).

## Media and data

- `Image(src: string, alt: string, aspectRatio?: number, radius?: Radius, fit?: "cover" | "contain")` — Photo from a URL the user or a tool gave; never invent a URL. If it fails to load, an empty photo placeholder shows. aspectRatio is 0.2 to 5 (default 1.5).
- `Icon(name: string, size?: "sm" | "md" | "lg" | "xl", color?: Color)` — Lucide icon by name, e.g. "map-pin".
- `Table(columns: string[], rows: any[][])` — Each row lists its cells in column order; a cell may be a component. Number columns align right.
- `Chart(type: "bar" | "line" | "area" | "pie" | "donut" | "scatter", data: Record<string, string | number>[], x?: string, series?: string[], format?: "number" | "percent", stacked?: boolean, height?: number)` — Rows of data; x is the category key (a number key for scatter), series the value keys (default: every number key). format applies to pie and donut only: "percent" shows each slice as a share of the total, "number" its value. stacked stacks bar and area series. height sets the plot height in px; pie and donut ignore it and size themselves.

## Play

- `Flashcard(front: string | Node[], back: string | Node[], hint?: string)` — Card that flips between front and back when tapped. Put several in a Carousel or Grid.
- `Celebration(when: boolean)` — Bursts confetti when its condition turns true, e.g. Celebration($score == 5) at the end of a quiz.

## Drawing

- `Svg(children: (Circle | Ellipse | Rect | Line | Path | Polyline | Polygon | SvgText | G)[], viewBox: string, label?: string, width?: Length, height?: Length)` — A drawing for steps, parts, mechanisms, diagrams and layouts. Scales to its width; its shapes take expressions, so state can move them. label says in a few words what it shows, for screen readers: always give one.
- `G(children: (Circle | Ellipse | Rect | Line | Path | Polyline | Polygon | SvgText)[], transform?: string, opacity?: number)` — Group; transform like "rotate(30 50 50)" or "translate(10 0)"; one with the wrong number of arguments is dropped.
- `Circle(cx: number, cy: number, r: number, fill?: Color, stroke?: Color, strokeWidth?: number, opacity?: number)` — fill defaults to the text color; with only a stroke it stays unfilled.
- `Ellipse(cx: number, cy: number, rx: number, ry: number, fill?: Color, stroke?: Color, strokeWidth?: number, opacity?: number)` — fill defaults to the text color; with only a stroke it stays unfilled.
- `Rect(x: number, y: number, width: number, height: number, fill?: Color, stroke?: Color, strokeWidth?: number, opacity?: number, rx?: number)` — rx rounds the corners; fill defaults to the text color, and with only a stroke it stays unfilled.
- `Line(x1: number, y1: number, x2: number, y2: number, stroke?: Color, strokeWidth?: number, opacity?: number)` — Stroked in the text color, 2 wide, unless stroke and strokeWidth are set.
- `Path(d: string, fill?: Color, stroke?: Color, strokeWidth?: number, opacity?: number)` — d is SVG path data only (M, L, C, A, Z...), else nothing draws; unfilled unless fill is set.
- `Polyline(points: string, fill?: Color, stroke?: Color, strokeWidth?: number, opacity?: number)` — points like "0,0 10,5 20,0".
- `Polygon(points: string, fill?: Color, stroke?: Color, strokeWidth?: number, opacity?: number)` — Closed shape; points like "0,0 10,5 20,0". fill defaults to the text color; with only a stroke it stays unfilled.
- `SvgText(text: string, x: number, y: number, size?: number, fill?: Color, anchor?: "start" | "middle" | "end", weight?: "normal" | "medium" | "semibold")` — A text label at x, y; anchor sets which end sits on x.

## Built-in @Functions

- `Append(list: any[], item: any) → any[]` — Copy of the list with item added at the end
- `Prepend(list: any[], item: any) → any[]` — Copy of the list with item added at the start
- `Concat(list: any[], more: any[]) → any[]` — Joins two lists
- `Remove(list: any[], field: string, value: any) → any[]` — Copy without the items whose field equals value; field "" compares the items themselves
- `RemoveAt(list: any[], index: number) → any[]` — Copy without the item at index (0-based; negative counts from the end)
- `Update(list: any[], field: string, value: any, setField: string, setValue: any) → any[]` — Copy where items whose field equals value get setField set to setValue
- `Toggle(list: any[], item: any) → any[]` — Adds item if missing, removes it if present (a set of strings or numbers)
- `Includes(list: any[] | string, item: any) → boolean` — True if the list has item, or the text contains it
- `Find(list: any[], field: string, value: any) → any` — First item whose field equals value, or null
- `IndexOf(list: any[], item: any) → number` — Index of item in the list, or -1
- `Take(list: any[], n: number) → any[]` — The first n items; a negative n takes the last n
- `Slice(list: any[] | string, start: number, end?: number) → any[] | string` — Items, or characters of text, from start up to end (not included); negative counts from the end
- `Unique(list: any[]) → any[]` — Distinct items in first-seen order
- `Reverse(list: any[]) → any[]` — Copy in reverse order
- `Range(start: number, end: number, step?: number) → number[]` — Numbers from start up to end (not included) by step (default 1), e.g. @Range(0, 3) is [0, 1, 2]
- `Pick(list: any[]) → any` — A random item, or null for an empty list; draws anew each time, so call it inside @Set
- `Shuffle(list: any[]) → any[]` — Copy in random order; call it inside @Set
- `Flatten(list: any[]) → any[]` — One list from a list of lists, e.g. [[1, 2], [3]] is [1, 2, 3]
- `Chunk(list: any[], size: number) → any[][]` — The list cut into lists of size items, e.g. for weeks of 7 days or pages
- `Pow(base: number, exponent: number) → number` — base raised to exponent
- `Sqrt(number: number) → number` — Square root; null for a negative number
- `Random(min: number, max: number, integer?: boolean) → number` — Random number from min to max (integer true: a whole number, max included); draws anew each time, so call it inside @Set
- `Clamp(number: number, min: number, max: number) → number` — number kept between min and max
- `Percent(part: number, total: number) → number` — part / total * 100, e.g. @Percent(3, 4) is 75; 0 when total is 0
- `Lerp(a: number, b: number, t: number) → number` — The value a fraction t of the way from a to b
- `Allocate(total: number, weights: number[], decimals?: number) → number[]` — Splits total in proportion to weights, rounded to decimals (default 2), so the parts add up to exactly total, e.g. @Allocate(100, [1, 1, 1]) is [33.34, 33.33, 33.33]
- `Payment(principal: number, rate: number, periods: number) → number` — Payment per period that repays principal over periods at rate percent per period, e.g. a 30-year loan at 6% a year: @Payment(300000, 6 / 12, 360)
- `Convert(value: number, from: string, to: string) → number` — value from one unit to another: mm cm m km in ft yd mi; mg g kg oz lb st; ml l tsp tbsp floz cup pt qt gal (US); m/s km/h mph kn; m2 km2 ft2 ha acre; c f k
- `Format(value: number, kind?: "number" | "currency" | "percent" | "compact", decimals?: number, currency?: string) → string` — Number as text: "number" 12,345.6, "currency" $12,345.68 (currency is a code like "EUR"), "percent" 45 -> 45%, "compact" 1.2M ($1.2M with a currency)
- `Join(list: any[], sep?: string, field?: string) → string` — Joins the items (or their field) into text with sep (default ", "), skipping nulls
- `Plural(n: number, word: string, plural?: string) → string` — Count and word: @Plural(1, "guest") is "1 guest", 3 gives "3 guests"; plural defaults to word + "s"
- `Pad(value: string | number, length: number, char?: string) → string` — Pads the start of value to length with char (default "0"), e.g. 7 -> "07"
- `Upper(text: string) → string` — Text in upper case
- `Lower(text: string) → string` — Text in lower case
- `Trim(text: string) → string` — Text without spaces at the start and end
- `Capitalize(text: string) → string` — Each word with a capital first letter, e.g. "new york" is "New York"
- `Split(text: string, sep?: string) → string[]` — List of the parts of text between sep (default ","), each trimmed, empty parts dropped, e.g. @Split("a, b,,c") is ["a", "b", "c"]
- `Replace(text: string, find: string, replacement: string) → string` — Text with every find replaced by replacement
- `Duration(seconds: number, style?: "short" | "clock") → string` — Seconds as text: "short" 1h 20m, 4m 05s, 45s (default); "clock" 1:20:00, 4:05
- `Default(value?: any, fallback: any) → any` — value, or fallback when value is null, "" or not a number, e.g. an empty number input: @Default($weight, 0)
- `MixColor(from: string, to: string, t: number) → string` — The hex color a fraction t of the way from one hex color to another, e.g. @MixColor("#ffffff", "#0285ff", 0.5) for a heatmap or a tint
- `Now() → string` — The current date and time as an ISO string
- `Today() → string` — Today's date in the viewer's time zone, as "YYYY-MM-DD"
- `FormatDate(date: string | number, style?: "date" | "short" | "long" | "weekday" | "month" | "time" | "datetime" | "iso") → string` — A date as text: "date" Oct 9, 2026 (default), "short" Oct 9, "long" Friday, October 9, 2026, "weekday" Fri, "month" Oct 2026, "time" 9:30 PM, "datetime", "iso" 2026-10-09. Dates are "YYYY-MM-DD", ISO or a timestamp; "time" and "datetime" need a timestamp or an ISO date-time, as a plain date has no time
- `AddDays(date: string | number, days: number) → string` — The date days later (negative: earlier), as "YYYY-MM-DD"
- `AddMonths(date: string | number, months: number) → string` — The date months later (negative: earlier), kept within the month (Jan 31 + 1 is Feb 28), as "YYYY-MM-DD"; 12 months is a year
- `DaysBetween(from: string | number, to: string | number) → number` — Calendar days from one date to another (negative if to is earlier)
- `MonthsBetween(from: string | number, to: string | number) → number` — Whole months from one date to another (negative if to is earlier); @Floor(@MonthsBetween(birthday, @Today()) / 12) is an age
- `StartOf(date: string | number, unit: "week" | "month" | "year") → string` — First day of the date's "week" (Monday), "month" or "year", as "YYYY-MM-DD"
- `GroupBy(rows: any[], key: string, field?: string, agg?: "sum" | "avg" | "count" | "min" | "max") → {key: string | number, value: number}[]` — One row per distinct key, in first-seen order; value is agg of field (default "sum"), or the row count without a field
- `Pivot(rows: any[], rowKey: string, colKey: string, field?: string, agg?: "sum" | "avg" | "count" | "min" | "max") → Record<string, string | number>[]` — One row per rowKey value, under key, with a column per colKey value holding agg of field, for stacked or grouped charts
- `Top(rows: any[], field: string, n: number, direction?: "desc" | "asc") → any[]` — The n rows with the largest field ("asc": the smallest)
- `Between(rows: any[], field: string, min?: any, max?: any) → any[]` — Rows whose field is from min to max, both included; compares numbers, dates by day ("YYYY-MM-DD", ISO or a timestamp), or text. Leave min or max null for an open end
- `Bucket(rows: any[], dateField: string, unit: "day" | "week" | "month", field?: string, agg?: "sum" | "avg" | "count" | "min" | "max") → {key: string | number, value: number}[]` — Rows per day, week (from Monday) or month of dateField, in date order, empty periods 0 for sum and count; key is "YYYY-MM-DD", or "YYYY-MM" for months
- `Cumulative(rows: any[], field: string) → any[]` — Copy of the rows with field replaced by its running total (field "" for a list of numbers)
- `MovingAvg(rows: any[], field: string, window: number) → any[]` — Copy of the rows with field replaced by the average of its last window values (field "" for a list of numbers)
- `Change(current: number, previous: number) → number` — Percent change from previous to current, e.g. @Change(120, 100) is 20; null when previous is 0
- `Histogram(values: number[], bins: number, min?: number, max?: number) → {key: string, value: number}[]` — Counts numbers into equal-width bins as {key, value} rows: key is the bin's start, value the count; min and max fix the range, default the data's
- `Stats(values: number[]) → {count: number, min: number, max: number, mean: number, median: number, stdev: number}` — Summary of numbers, all zeros for an empty list
