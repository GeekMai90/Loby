/**
 * [INPUT]: 依赖 CodeMirror 6
 * [OUTPUT]: 对外提供 MarkdownSyntaxConstruct、collectMarkdownSyntaxConstructs、isMarkdownSyntaxConstructActive、markdownTableTransactionRequiresRebuild、markdownSyntaxDecorations，并渲染等高切换的分隔线、可编辑完整源码的链接、任务列表、围栏代码、GFM 表格及脚注定义
 * [POS]: 编辑器 feature 的 Markdown 所见即所得边界，按段落语法树复用行内标记，任务框点击时定位当前源码；分隔线阅读态和源码态保持同一行盒，任务项与表格通过明确入口恢复源码，表格按需读取单元格，同表内移动光标复用块级装饰
 * [PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
 */
import { syntaxTree } from "@codemirror/language";
import { StateField, type EditorState, type Extension, type Range, type Transaction } from "@codemirror/state";
import { Decoration, EditorView, ViewPlugin, WidgetType, type DecorationSet, type ViewUpdate } from "@codemirror/view";

interface DocumentRange {
  from: number;
  to: number;
}

type MarkerRange = DocumentRange;

export interface MarkdownSyntaxConstruct extends DocumentRange {
  kind: string;
  contentFrom: number;
  contentTo: number;
  markers: MarkerRange[];
  className?: string;
  checked?: boolean;
  checkPosition?: number;
  label?: string;
  table?: MarkdownTableData;
}

interface MarkdownTableData {
  headers: string[];
  rows: string[][];
}

interface MarkdownSyntaxDecorations {
  decorations: DecorationSet;
  atomicRanges: DecorationSet;
  constructs: MarkdownSyntaxConstruct[];
}

const STANDARD_CONSTRUCTS = new Set([
  "ATXHeading1",
  "ATXHeading2",
  "ATXHeading3",
  "ATXHeading4",
  "HorizontalRule",
  "StrongEmphasis",
  "Emphasis",
  "Strikethrough",
  "InlineCode",
  "FencedCode",
  "Table",
  "Link",
  "ListMark",
  "QuoteMark",
  "LobyUnderline",
]);

const CUSTOM_SYNTAX_EXCLUDED_NODES = new Set([
  "InlineCode",
  "CodeBlock",
  "FencedCode",
  "CodeText",
  "Table",
  "Link",
  "Image",
  "Autolink",
  "URL",
]);

export function collectMarkdownSyntaxConstructs(
  state: EditorState,
  ranges: readonly DocumentRange[] = [{ from: 0, to: state.doc.length }],
): MarkdownSyntaxConstruct[] {
  return collectSyntax(state, ranges);
}

type ParagraphCache = WeakMap<ReturnType<typeof syntaxTree>, { from: number; items: MarkdownSyntaxConstruct[] }>;

function shiftInline(item: MarkdownSyntaxConstruct, delta: number): MarkdownSyntaxConstruct {
  if (!delta) return item;
  return {
    ...item,
    from: item.from + delta,
    to: item.to + delta,
    contentFrom: item.contentFrom + delta,
    contentTo: item.contentTo + delta,
    markers: item.markers.map(({ from, to }) => ({ from: from + delta, to: to + delta })),
  };
}

function collectSyntax(state: EditorState, ranges: readonly DocumentRange[], cache?: ParagraphCache) {
  const constructs: MarkdownSyntaxConstruct[] = [];
  const seen = new Set<string>();
  const tree = syntaxTree(state);

  for (const range of ranges) {
    let paragraphStart = -1;
    tree.iterate({
      from: range.from,
      to: range.to,
      enter(ref) {
        // 只复用语法树确认未变的完整单行段落。跨行、视口截断和外部上下文仍按原路径解析。
        if (
          cache &&
          ranges.length === 1 &&
          ref.name === "Paragraph" &&
          ref.tree?.children.length &&
          ref.from >= range.from &&
          ref.to <= range.to
        ) {
          const line = state.doc.lineAt(ref.from);
          if (line.from === ref.from && line.to === ref.to) {
            const previous = cache.get(ref.tree);
            if (previous) {
              for (const item of previous.items) constructs.push(shiftInline(item, ref.from - previous.from));
              return false;
            }
            paragraphStart = constructs.length;
          }
        }
        if (!STANDARD_CONSTRUCTS.has(ref.name)) return;
        const node = ref.node;
        const key = `${ref.name}:${node.from}:${node.to}`;
        if (seen.has(key)) return;

        const construct = createStandardConstruct(state, ref.name, node);
        if (!construct) return;
        seen.add(key);
        constructs.push(construct);
        if (ref.name === "Table") return false;
      },
      leave(ref) {
        if (paragraphStart !== -1 && ref.name === "Paragraph" && ref.tree) {
          cache?.set(ref.tree, { from: ref.from, items: constructs.slice(paragraphStart) });
          paragraphStart = -1;
        }
      },
    });
  }

  collectCustomConstructs(state, tree, ranges, constructs, seen);
  return constructs.sort((left, right) => left.from - right.from || left.to - right.to);
}

export function isMarkdownSyntaxConstructActive(state: EditorState, construct: MarkdownSyntaxConstruct, editorHasFocus = true): boolean {
  if (!editorHasFocus) return false;

  return state.selection.ranges.some((range) => {
    if (range.empty) {
      if (
        construct.kind.startsWith("ATXHeading") ||
        construct.kind === "BulletListMarker" ||
        construct.kind === "TaskListItem" ||
        construct.kind === "FencedCode" ||
        construct.kind === "Table" ||
        construct.kind === "FootnoteDefinition" ||
        construct.kind === "Link"
      ) {
        const sourceTo = construct.kind === "Link" ? construct.to : construct.contentTo;
        return range.head >= construct.from && range.head <= sourceTo;
      }
      return range.head >= construct.contentFrom && range.head <= construct.contentTo;
    }
    return range.from < construct.to && range.to > construct.from;
  });
}

function createStandardConstruct(
  state: EditorState,
  name: string,
  node: ReturnType<typeof syntaxTree>["topNode"],
): MarkdownSyntaxConstruct | null {
  if (name === "Table") {
    const header = findDirectChild(node, "TableHeader");
    if (!header) return null;
    // 源码行和选区判断只需要边界，只有阅读态 widget 或显式读取才需要单元格。
    let data: MarkdownTableData | undefined;
    return {
      kind: name,
      from: node.from,
      to: node.to,
      contentFrom: node.from,
      contentTo: node.to,
      markers: [],
      get table() {
        if (!data) {
          const rows: string[][] = [];
          for (let child = node.firstChild; child; child = child.nextSibling) {
            if (child.name === "TableRow") rows.push(collectTableCells(state, child));
          }
          data = { headers: collectTableCells(state, header), rows };
        }
        return data;
      },
    };
  }

  if (name === "FencedCode") {
    const codeMarks: MarkerRange[] = [];
    let codeText: DocumentRange | null = null;
    let child = node.firstChild;

    while (child) {
      if (child.name === "CodeMark") codeMarks.push({ from: child.from, to: child.to });
      if (child.name === "CodeText") codeText = { from: child.from, to: child.to };
      child = child.nextSibling;
    }

    const openingMark = codeMarks[0];
    if (!openingMark) return null;
    const openingLine = state.doc.lineAt(openingMark.from);
    const closingMark = codeMarks[1];

    return {
      kind: name,
      from: node.from,
      to: node.to,
      contentFrom: codeText?.from ?? Math.min(openingLine.to + 1, node.to),
      contentTo: codeText?.to ?? closingMark?.from ?? node.to,
      markers: [{ from: openingMark.from, to: openingLine.to }, ...(closingMark ? [closingMark] : [])],
    };
  }

  if (name === "HorizontalRule") {
    return {
      kind: name,
      from: node.from,
      to: node.to,
      contentFrom: node.from,
      contentTo: node.to,
      markers: [{ from: node.from, to: node.to }],
    };
  }

  if (name === "QuoteMark") {
    const line = state.doc.lineAt(node.from);
    const whitespace = state.sliceDoc(node.to, line.to).match(/^[\t ]+/)?.[0] ?? "";
    const marker = { from: node.from, to: node.to + whitespace.length };
    return {
      kind: name,
      from: line.from,
      to: line.to,
      contentFrom: marker.to,
      contentTo: line.to,
      markers: [marker],
    };
  }

  if (name === "ListMark") {
    const markerText = state.sliceDoc(node.from, node.to);
    if (!/^[-+*]$/.test(markerText)) return null;
    const line = state.doc.lineAt(node.from);
    const whitespace = state.sliceDoc(node.to, line.to).match(/^[\t ]+/)?.[0] ?? "";
    const task = findDirectChild(node.parent, "Task");
    const taskMarker = task ? findDirectChild(task, "TaskMarker") : null;
    if (taskMarker) {
      const markerSource = state.sliceDoc(taskMarker.from, taskMarker.to);
      return {
        kind: "TaskListItem",
        from: node.from,
        to: line.to,
        contentFrom: taskMarker.to,
        contentTo: line.to,
        markers: [{ from: node.from, to: taskMarker.to }],
        checked: /^\[[xX]\]$/.test(markerSource),
        checkPosition: taskMarker.from + 1,
      };
    }
    return {
      kind: "BulletListMarker",
      from: node.from,
      to: line.to,
      contentFrom: node.to + whitespace.length,
      contentTo: line.to,
      markers: [{ from: node.from, to: node.to }],
    };
  }

  const markers: MarkerRange[] = [];
  let child = node.firstChild;

  while (child) {
    if (isMarkerNode(name, child.name)) {
      markers.push({ from: child.from, to: child.to });
    }
    child = child.nextSibling;
  }

  if (!markers.length) return null;

  if (name.startsWith("ATXHeading")) {
    const marker = markers[0];
    const whitespace = state.sliceDoc(marker.to, node.to).match(/^[\t ]+/)?.[0] ?? "";
    marker.to += whitespace.length;
    return {
      kind: name,
      from: node.from,
      to: node.to,
      contentFrom: marker.to,
      contentTo: node.to,
      markers,
    };
  }

  if (name === "Link") {
    const source = state.sliceDoc(node.from, node.to);
    if (/^\[\^[^\]\n]+\]$/.test(source)) {
      if (state.sliceDoc(node.to, node.to + 1) === ":") return null;
      return {
        kind: "FootnoteReference",
        from: node.from,
        to: node.to,
        contentFrom: node.from + 2,
        contentTo: node.to - 1,
        markers: [
          { from: node.from, to: node.from + 2 },
          { from: node.to - 1, to: node.to },
        ],
        label: source.slice(2, -1),
        className: "cm-footnote-reference-rendered",
      };
    }

    const openingBracket = markers[0];
    const closingBracket = markers.find((marker) => state.sliceDoc(marker.from, marker.to) === "]");
    if (!closingBracket) return null;
    return {
      kind: name,
      from: node.from,
      to: node.to,
      contentFrom: openingBracket.to,
      contentTo: closingBracket.from,
      markers,
    };
  }

  return {
    kind: name,
    from: node.from,
    to: node.to,
    contentFrom: markers[0].to,
    contentTo: markers[markers.length - 1].from,
    markers,
    className:
      name === "StrongEmphasis"
        ? "cm-strong-rendered"
        : name === "Emphasis"
          ? "cm-emphasis-rendered"
          : name === "Strikethrough"
            ? "cm-strikethrough-rendered"
            : name === "LobyUnderline"
              ? "cm-underline-rendered"
              : undefined,
  };
}

function findDirectChild(node: ReturnType<typeof syntaxTree>["topNode"] | null, name: string) {
  let child = node?.firstChild ?? null;
  while (child) {
    if (child.name === name) return child;
    child = child.nextSibling;
  }
  return null;
}

function collectTableCells(state: EditorState, row: ReturnType<typeof syntaxTree>["topNode"]): string[] {
  const cells: string[] = [];
  let child = row.firstChild;
  while (child) {
    if (child.name === "TableCell") cells.push(state.sliceDoc(child.from, child.to).trim());
    child = child.nextSibling;
  }
  return cells;
}

function isMarkerNode(constructName: string, childName: string): boolean {
  if (constructName === "StrongEmphasis" || constructName === "Emphasis") return childName === "EmphasisMark";
  if (constructName === "Strikethrough") return childName === "StrikethroughMark";
  if (constructName === "InlineCode") return childName === "CodeMark";
  if (constructName === "Link") return childName === "LinkMark" || childName === "URL";
  if (constructName === "LobyUnderline") return childName === "LobyUnderlineMark";
  return constructName.startsWith("ATXHeading") && childName === "HeaderMark";
}

const FOOTNOTE_DEFINITION_PATTERN = /^[\t ]{0,3}\[\^([^\]\n]+)\]:[\t ]*/;
const HIGHLIGHT_PATTERN = /==(?!=)([^\n]+?)(?<!\\)==(?![=])/g;

function collectCustomConstructs(
  state: EditorState,
  tree: ReturnType<typeof syntaxTree>,
  ranges: readonly DocumentRange[],
  constructs: MarkdownSyntaxConstruct[],
  seen: Set<string>,
) {
  const visitedLines = new Set<number>();

  for (const range of ranges) {
    const startLine = state.doc.lineAt(range.from).number;
    const endLine = state.doc.lineAt(range.to).number;

    for (let lineNumber = startLine; lineNumber <= endLine; lineNumber += 1) {
      if (visitedLines.has(lineNumber)) continue;
      visitedLines.add(lineNumber);
      const line = state.doc.line(lineNumber);
      const text = line.text;

      if (text.includes("[^")) {
        const footnoteDefinition = text.match(FOOTNOTE_DEFINITION_PATTERN);
        if (footnoteDefinition) {
          const markerTo = line.from + footnoteDefinition[0].length;
          const key = `FootnoteDefinition:${line.from}:${line.to}`;
          if (!seen.has(key)) {
            seen.add(key);
            constructs.push({
              kind: "FootnoteDefinition",
              from: line.from,
              to: line.to,
              contentFrom: markerTo,
              contentTo: line.to,
              markers: [{ from: line.from, to: markerTo }],
              label: footnoteDefinition[1],
              className: "cm-footnote-definition-content",
            });
          }
        }
      }

      if (text.includes("==")) {
        for (const match of text.matchAll(HIGHLIGHT_PATTERN)) {
          const markerLength = 2;
          const from = line.from + match.index;
          const to = from + match[0].length;
          const contentFrom = from + markerLength;
          const contentTo = to - markerLength;
          const key = `cm-highlight-rendered:${from}:${to}`;
          if (seen.has(key) || isEscaped(text, match.index) || isInsideExcludedSyntax(tree, contentFrom)) continue;

          seen.add(key);
          constructs.push({
            kind: "Highlight",
            from,
            to,
            contentFrom,
            contentTo,
            markers: [
              { from, to: contentFrom },
              { from: contentTo, to },
            ],
            className: "cm-highlight-rendered",
          });
        }
      }
    }
  }
}

function isEscaped(line: string, markerIndex: number): boolean {
  let slashCount = 0;
  for (let index = markerIndex - 1; index >= 0 && line[index] === "\\"; index -= 1) slashCount += 1;
  return slashCount % 2 === 1;
}

function isInsideExcludedSyntax(tree: ReturnType<typeof syntaxTree>, position: number): boolean {
  let node: ReturnType<(typeof tree)["resolveInner"]> | null = tree.resolveInner(position, 1);
  while (node) {
    if (CUSTOM_SYNTAX_EXCLUDED_NODES.has(node.name)) return true;
    node = node.parent;
  }
  return false;
}

function getHeadingLevel(kind: string): number | null {
  const match = kind.match(/^ATXHeading([1-6])$/);
  return match ? Number(match[1]) : null;
}

function addFencedCodeLineDecorations(
  state: EditorState,
  construct: MarkdownSyntaxConstruct,
  active: boolean,
  decorations: Range<Decoration>[],
) {
  const startLineNumber = state.doc.lineAt(construct.from).number;
  const endLineNumber = state.doc.lineAt(construct.to).number;
  const closingMarker = construct.markers[1];
  const closingLineNumber = closingMarker ? state.doc.lineAt(closingMarker.from).number : null;

  for (let lineNumber = startLineNumber; lineNumber <= endLineNumber; lineNumber += 1) {
    const classes = ["cm-code-block-line"];
    if (lineNumber === startLineNumber) classes.push("cm-code-block-start", "cm-code-block-boundary");
    if (lineNumber === endLineNumber) classes.push("cm-code-block-end");
    if (lineNumber === closingLineNumber) classes.push("cm-code-block-boundary");
    if (active) classes.push("cm-code-block-source-active");
    decorations.push(Decoration.line({ class: classes.join(" ") }).range(state.doc.line(lineNumber).from));
  }
}

function addTableSourceLineDecorations(state: EditorState, construct: MarkdownSyntaxConstruct, decorations: Range<Decoration>[]) {
  const startLineNumber = state.doc.lineAt(construct.from).number;
  const endLineNumber = state.doc.lineAt(construct.to).number;

  for (let lineNumber = startLineNumber; lineNumber <= endLineNumber; lineNumber += 1) {
    const classes = ["cm-table-line"];
    if (lineNumber === startLineNumber) classes.push("cm-table-source-start", "cm-table-source-header");
    if (lineNumber === startLineNumber + 1) classes.push("cm-table-source-delimiter");
    if (lineNumber === endLineNumber) classes.push("cm-table-source-end");
    decorations.push(Decoration.line({ class: classes.join(" ") }).range(state.doc.line(lineNumber).from));
  }
}

class TaskCheckboxWidget extends WidgetType {
  constructor(
    private readonly checkOffset: number,
    private readonly checked: boolean,
  ) {
    super();
  }

  eq(other: TaskCheckboxWidget) {
    return other.checkOffset === this.checkOffset && other.checked === this.checked;
  }

  toDOM(view: EditorView) {
    const checkbox = document.createElement("button");
    checkbox.type = "button";
    checkbox.className = "cm-task-checkbox";
    checkbox.dataset.checked = String(this.checked);
    checkbox.setAttribute("role", "checkbox");
    checkbox.setAttribute("aria-checked", String(this.checked));
    checkbox.setAttribute("aria-label", this.checked ? "标记为未完成" : "标记为已完成");
    checkbox.addEventListener("click", (event) => {
      event.preventDefault();
      event.stopPropagation();
      // 前文编辑会平移 widget，点击时从当前 DOM 定位 Markdown 标记。
      if (!view.contentDOM.contains(checkbox)) return;
      const position = view.posAtDOM(checkbox) + this.checkOffset;
      if (!/^\[[ xX]\]$/.test(view.state.sliceDoc(position - 1, position + 2))) return;
      view.dispatch({
        changes: {
          from: position,
          to: position + 1,
          insert: this.checked ? " " : "x",
        },
      });
      view.focus();
    });
    return checkbox;
  }

  ignoreEvent() {
    return true;
  }
}

class FootnoteDefinitionLabelWidget extends WidgetType {
  constructor(private readonly label: string) {
    super();
  }

  eq(other: FootnoteDefinitionLabelWidget) {
    return other.label === this.label;
  }

  toDOM() {
    const label = document.createElement("button");
    label.type = "button";
    label.className = "cm-footnote-definition-label";
    label.dataset.footnoteLabel = this.label;
    label.setAttribute("aria-label", `返回脚注 ${this.label} 的正文引用`);
    label.title = "返回正文引用";
    label.textContent = this.label;
    return label;
  }

  ignoreEvent() {
    return false;
  }
}

class MarkdownTableWidget extends WidgetType {
  private readonly signature: string;

  constructor(private readonly table: MarkdownTableData) {
    super();
    this.signature = JSON.stringify(table);
  }

  eq(other: MarkdownTableWidget) {
    return other.signature === this.signature;
  }

  toDOM(view: EditorView) {
    const table = document.createElement("div");
    table.className = "cm-table-widget";
    table.tabIndex = 0;
    table.setAttribute("role", "table");
    table.setAttribute("aria-label", "Markdown 表格，点击编辑源码");
    const columnCount = Math.max(this.table.headers.length, ...this.table.rows.map((row) => row.length), 1);
    table.style.setProperty("--cm-table-column-count", String(columnCount));

    table.append(createTableWidgetRow(this.table.headers, columnCount, true));
    for (const row of this.table.rows) table.append(createTableWidgetRow(row, columnCount, false));

    const revealSource = () => {
      const tablePosition = view.posAtDOM(table);
      revealMarkdownSource(view, tablePosition);
    };
    table.addEventListener("click", revealSource);
    table.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault();
      revealSource();
    });
    return table;
  }

  ignoreEvent() {
    return true;
  }
}

function revealMarkdownSource(view: EditorView, anchor: number) {
  view.focus();
  view.dispatch({ selection: { anchor } });
}

function createTableWidgetRow(cells: string[], columnCount: number, header: boolean) {
  const row = document.createElement("div");
  row.className = header ? "cm-table-widget-row cm-table-widget-header" : "cm-table-widget-row";
  row.setAttribute("role", "row");
  for (let index = 0; index < columnCount; index += 1) {
    const cell = document.createElement("div");
    cell.className = "cm-table-widget-cell";
    cell.setAttribute("role", header ? "columnheader" : "cell");
    cell.textContent = cells[index] || "\u00a0";
    row.append(cell);
  }
  return row;
}

// 固定样式共享 Decoration 实例，范围和脚注标签仍按当前文稿计算。
const inlineMarks = new Map<string, Decoration>();
function inlineMark(className: string, label?: string) {
  if (label) return Decoration.mark({ class: className, attributes: { "data-footnote-label": label } });
  let mark = inlineMarks.get(className);
  if (!mark) {
    mark = Decoration.mark({ class: className });
    inlineMarks.set(className, mark);
  }
  return mark;
}

const hiddenMarker = Decoration.replace({});
const taskLine = Decoration.line({ class: "cm-task-list-line" });
const bulletLine = Decoration.line({ class: "cm-unordered-list-line" });

function buildMarkdownSyntaxDecorations(view: EditorView, cache: ParagraphCache): MarkdownSyntaxDecorations {
  const decorations: Range<Decoration>[] = [];
  const atomicRanges: Range<Decoration>[] = [];
  const constructs = collectSyntax(view.state, view.visibleRanges, cache);
  const hasFocus = view.hasFocus;
  let hasFootnoteDefinition = false;

  for (const construct of constructs) {
    const active = isMarkdownSyntaxConstructActive(view.state, construct, hasFocus);
    const headingLevel = getHeadingLevel(construct.kind);
    if (headingLevel) {
      decorations.push(
        Decoration.line({ class: `cm-heading-line cm-heading-level-${headingLevel}` }).range(view.state.doc.lineAt(construct.from).from),
      );
    }
    if (construct.className && construct.contentFrom < construct.contentTo) {
      const label = construct.kind === "FootnoteReference" ? construct.label : undefined;
      decorations.push(inlineMark(construct.className, label).range(construct.contentFrom, construct.contentTo));
    }
    if (construct.kind === "BulletListMarker") {
      decorations.push(bulletLine.range(view.state.doc.lineAt(construct.from).from));
    }
    if (construct.kind === "TaskListItem") {
      decorations.push(taskLine.range(view.state.doc.lineAt(construct.from).from));
      if (active) continue;
      const marker = construct.markers[0];
      const checkbox = Decoration.replace({
        widget: new TaskCheckboxWidget((construct.checkPosition ?? marker.from) - marker.from, construct.checked === true),
      }).range(marker.from, marker.to);
      decorations.push(checkbox);
      atomicRanges.push(checkbox);
      if (construct.checked && construct.contentFrom < construct.contentTo) {
        decorations.push(inlineMark("cm-task-list-content-completed").range(construct.contentFrom, construct.contentTo));
      }
      continue;
    }
    if (construct.kind === "FencedCode") {
      addFencedCodeLineDecorations(view.state, construct, active, decorations);
    }
    if (construct.kind === "Table") {
      if (active) {
        addTableSourceLineDecorations(view.state, construct, decorations);
      }
      continue;
    }
    if (construct.kind === "FootnoteDefinition") {
      const lineClasses = ["cm-footnote-definition-line"];
      if (!hasFootnoteDefinition) lineClasses.push("cm-footnote-definition-first");
      hasFootnoteDefinition = true;
      decorations.push(Decoration.line({ class: lineClasses.join(" ") }).range(view.state.doc.lineAt(construct.from).from));
      if (active) continue;
      const marker = construct.markers[0];
      const replacement = Decoration.replace({
        widget: new FootnoteDefinitionLabelWidget(construct.label ?? ""),
      }).range(marker.from, marker.to);
      decorations.push(replacement);
      atomicRanges.push(replacement);
      continue;
    }
    if (construct.kind === "HorizontalRule") {
      decorations.push(
        Decoration.line({
          class: active ? "cm-horizontal-rule-source-line" : "cm-horizontal-rule-line",
          attributes: active ? undefined : { "data-horizontal-rule-position": String(construct.from) },
        }).range(view.state.doc.lineAt(construct.from).from),
      );
      if (active) continue;
    }
    if (active) continue;
    if (construct.kind === "BulletListMarker") {
      const marker = construct.markers[0];
      decorations.push(inlineMark("cm-unordered-list-marker-rendered").range(marker.from, marker.to));
      continue;
    }
    for (const marker of construct.markers) {
      if (marker.from >= marker.to) continue;
      const replacement = hiddenMarker.range(marker.from, marker.to);
      decorations.push(replacement);
      atomicRanges.push(replacement);
    }
  }

  return {
    decorations: Decoration.set(decorations, true),
    atomicRanges: Decoration.set(atomicRanges, true),
    constructs,
  };
}

/**
 * 选区对视口装饰的唯一影响，是决定哪些构造显示 Markdown 源码。
 * 没有任何构造的激活态翻转时，这一帧的装饰与上一帧逐字节相同，
 * 重跑语法树遍历、逐行正则、排序与 RangeSet 构造只是白付账。
 */
function markdownSyntaxActiveStateChanged(constructs: readonly MarkdownSyntaxConstruct[], update: ViewUpdate): boolean {
  const editorHasFocus = update.view.hasFocus;
  return constructs.some(
    (construct) =>
      isMarkdownSyntaxConstructActive(update.startState, construct, editorHasFocus) !==
      isMarkdownSyntaxConstructActive(update.state, construct, editorHasFocus),
  );
}

const markdownSyntaxViewDecorations = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    atomicRanges: DecorationSet;
    private constructs: MarkdownSyntaxConstruct[];
    private readonly paragraphs: ParagraphCache = new WeakMap();

    constructor(view: EditorView) {
      const result = buildMarkdownSyntaxDecorations(view, this.paragraphs);
      this.decorations = result.decorations;
      this.atomicRanges = result.atomicRanges;
      this.constructs = result.constructs;
    }

    update(update: ViewUpdate) {
      if (!update.docChanged && !update.viewportChanged && !update.selectionSet && !update.focusChanged) return;
      // 文档与视口都没动时，缓存的构造仍然成立，只需检查激活态是否翻转
      if (
        !update.docChanged &&
        !update.viewportChanged &&
        !update.focusChanged &&
        !markdownSyntaxActiveStateChanged(this.constructs, update)
      ) {
        return;
      }
      const result = buildMarkdownSyntaxDecorations(update.view, this.paragraphs);
      this.decorations = result.decorations;
      this.atomicRanges = result.atomicRanges;
      this.constructs = result.constructs;
    }
  },
  {
    decorations: (plugin) => plugin.decorations,
    provide: (plugin) => EditorView.atomicRanges.of((view) => view.plugin(plugin)?.atomicRanges ?? Decoration.none),
  },
);

const horizontalRuleSourceInteraction = EditorView.domEventHandlers({
  mousedown(event, view) {
    if (event.button !== 0 || !(event.target instanceof Element)) return false;

    const line = event.target.closest<HTMLElement>(".cm-horizontal-rule-line");
    const position = Number(line?.dataset.horizontalRulePosition);
    if (!Number.isSafeInteger(position) || position < 0 || position > view.state.doc.length) return false;

    event.preventDefault();
    event.stopPropagation();
    revealMarkdownSource(view, position);
    return true;
  },
});

function buildMarkdownTableDecorations(state: EditorState) {
  const decorations: Range<Decoration>[] = [];
  const tree = syntaxTree(state);

  tree.iterate({
    enter(reference) {
      if (reference.name !== "Table") return;
      const construct = createStandardConstruct(state, "Table", reference.node);
      if (construct && !isMarkdownSyntaxConstructActive(state, construct) && construct.table) {
        decorations.push(
          Decoration.replace({ block: true, widget: new MarkdownTableWidget(construct.table) }).range(construct.from, construct.to),
        );
      }
      return false;
    },
  });

  return { decorations: Decoration.set(decorations, true), tree };
}

function tableAt(state: EditorState, position: number) {
  const tree = syntaxTree(state);
  let node: typeof tree.topNode | null = tree.resolveInner(position, position === state.doc.length ? -1 : 1);
  while (node && node.name !== "Table") node = node.parent;
  return node;
}

function selectionTouchesTableSyntax(state: EditorState): boolean {
  return state.selection.ranges.some((range) => tableAt(state, range.from) || (!range.empty && tableAt(state, range.to)));
}

function decorationTouchesChangedRange(decorations: DecorationSet, transaction: Transaction): boolean {
  let touches = false;
  transaction.changes.iterChangedRanges((fromA, toA) => {
    if (touches) return;
    decorations.between(Math.max(0, fromA - 1), Math.min(transaction.startState.doc.length, Math.max(fromA + 1, toA + 1)), () => {
      touches = true;
    });
  });
  return touches;
}

function changedLinesContainTableSignal(transaction: Transaction): boolean {
  let containsSignal = false;
  transaction.changes.iterChanges((fromA, toA, fromB, toB) => {
    if (containsSignal) return;
    if (transaction.startState.sliceDoc(fromA, toA).includes("|")) {
      containsSignal = true;
      return;
    }

    const startLine = Math.max(1, transaction.newDoc.lineAt(fromB).number - 1);
    const endLine = Math.min(transaction.newDoc.lines, transaction.newDoc.lineAt(toB).number + 1);
    for (let lineNumber = startLine; lineNumber <= endLine; lineNumber += 1) {
      if (transaction.newDoc.line(lineNumber).text.includes("|")) {
        containsSignal = true;
        return;
      }
    }
  });
  return containsSignal;
}

export function markdownTableTransactionRequiresRebuild(decorations: DecorationSet, transaction: Transaction, canReuse = true): boolean {
  if (transaction.docChanged) {
    if (decorationTouchesChangedRange(decorations, transaction) || changedLinesContainTableSignal(transaction)) return true;
  }
  if (!transaction.selection) return false;
  const { startState, state } = transaction;
  const before = startState.selection;
  const after = state.selection;
  // 仅放行同一语法树、同一表格内部的单光标移动。跨表、选区和正文变化走原路径。
  if (
    canReuse &&
    !transaction.docChanged &&
    before.ranges.length === 1 &&
    after.ranges.length === 1 &&
    before.main.empty &&
    after.main.empty &&
    syntaxTree(startState) === syntaxTree(state)
  ) {
    const table = tableAt(startState, before.main.head);
    if (table && after.main.head >= table.from && after.main.head < table.to) return false;
    return Boolean(table || tableAt(state, after.main.head));
  }
  return selectionTouchesTableSyntax(startState) || selectionTouchesTableSyntax(state);
}

const markdownTableDecorations = StateField.define<{ decorations: DecorationSet; tree: ReturnType<typeof syntaxTree> | null }>({
  create: buildMarkdownTableDecorations,
  update(value, transaction) {
    if (!transaction.docChanged && !transaction.selection) return value;
    // 后台解析可独立推进，只有上次重建所用的语法树仍有效时才能复用。
    const { decorations, tree } = value;
    if (markdownTableTransactionRequiresRebuild(decorations, transaction, tree === syntaxTree(transaction.startState))) {
      return buildMarkdownTableDecorations(transaction.state);
    }
    return transaction.docChanged ? { decorations: decorations.map(transaction.changes), tree: null } : value;
  },
  provide: (field) => [
    EditorView.decorations.from(field, (value) => value.decorations),
    EditorView.atomicRanges.of((view) => view.state.field(field).decorations),
  ],
});

export const markdownSyntaxDecorations: Extension = [
  markdownSyntaxViewDecorations,
  markdownTableDecorations,
  horizontalRuleSourceInteraction,
];
