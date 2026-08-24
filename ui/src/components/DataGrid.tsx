import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import {
  columnFilteringFeature, columnResizingFeature, columnSizingFeature, columnVisibilityFeature,
  createColumnHelper, createFilteredRowModel, createSortedRowModel, filterFn_includesString,
  filterFns, flexRender, globalFilteringFeature, rowSortingFeature, sortFn_alphanumeric,
  sortFn_basic, sortFn_datetime, sortFn_text, tableFeatures, useTable,
  type ColumnDef, type RowData,
} from "@tanstack/react-table";
import { useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown, ArrowUp, Clipboard } from "lucide-react";
import { toast } from "sonner";

/** Sorting, resizing and filtering come from TanStack Table; scrolling a hundred thousand rows
 *  without rendering them comes from its virtualizer. Both are headless — they own the
 *  behaviour and nothing else — so the look below is still this app's, and none of the three
 *  mechanics that a grid always ends up needing are written here by hand.
 *
 *  Declared once, at module scope, because the table is rebuilt whenever this object changes
 *  identity. */
const FEATURES = tableFeatures({
  columnFilteringFeature,
  globalFilteringFeature,
  rowSortingFeature,
  columnSizingFeature,
  columnResizingFeature,
  columnVisibilityFeature,
  filteredRowModel: createFilteredRowModel(),
  sortedRowModel: createSortedRowModel(),
  filterFns: { ...filterFns, includesString: filterFn_includesString },
  sortFns: {
    alphanumeric: sortFn_alphanumeric, basic: sortFn_basic,
    datetime: sortFn_datetime, text: sortFn_text,
  },
});

export type GridFeatures = typeof FEATURES;
export type GridColumns<T extends RowData> = ColumnDef<GridFeatures, T, any>[];

/** Column definitions for a `DataGrid`, typed against its feature set.
 *
 *  `const column = gridColumns<LogEntry>()` then `column.accessor("level", { … })` — the
 *  helper exists so a caller never has to name this file's feature tuple. */
export const gridColumns = <T extends RowData,>() => createColumnHelper<GridFeatures, T>();

/** A spreadsheet: a frozen header you sort by clicking and resize by dragging, a numbered
 *  gutter down the left, gridlines, and one row on screen per row you can see.
 *
 *  Deliberately generic. The Logs page is the first thing to want a real grid and it will not
 *  be the last — Drivers, Network and the inventory are all lists somebody wants sorted by a
 *  column — and the alternative is each of them growing its own sort state, its own resize
 *  handles, and its own idea of what a header looks like. */
export function DataGrid<T extends RowData>({
  rows, columns, query = "", rowHeight = 26, rowClass, getRowId, empty, detail,
  onSelect, status,
}: {
  rows: T[];
  columns: GridColumns<T>;
  /** Free text matched across every column. */
  query?: string;
  /** Every row is this tall: virtualization needs to know where row 40,000 is without having
   *  drawn the 39,999 above it. Cells are single-line for the same reason. */
  rowHeight?: number;
  rowClass?: (row: T) => string | undefined;
  getRowId?: (row: T, index: number) => string;
  empty?: ReactNode;
  /** The selected row, rendered in a bar above the grid — Excel's formula bar, and the answer
   *  to a cell too narrow for what is in it. */
  detail?: (row: T) => ReactNode;
  onSelect?: (row: T | null) => void;
  /** Anything extra for the status bar, beside the row count. */
  status?: ReactNode;
}) {
  const scroller = useRef<HTMLDivElement>(null);
  const [picked, setPicked] = useState<string | null>(null);

  const table = useTable({
    features: FEATURES,
    data: rows,
    columns,
    state: { globalFilter: query },
    globalFilterFn: "includesString",
    columnResizeMode: "onChange",
    getRowId,
    defaultColumn: { minSize: 52, size: 160 },
  });

  const shown = table.getRowModel().rows;
  const virtual = useVirtualizer({
    count: shown.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => rowHeight,
    // Enough that an ordinary wheel flick never shows a blank band, few enough that the DOM
    // stays the size of the window rather than the size of the buffer.
    overscan: 14,
  });

  const select = useCallback((row: (typeof shown)[number] | undefined) => {
    setPicked(row?.id ?? null);
    onSelect?.(row?.original ?? null);
  }, [onSelect]);

  // A selection that survived a refresh but not a filter change is a highlighted row nobody can
  // see. Drop it rather than leave the detail bar describing something off screen.
  useEffect(() => {
    if (picked !== null && !shown.some((row) => row.id === picked)) select(undefined);
  }, [picked, select, shown]);

  const move = (by: number) => {
    const at = shown.findIndex((row) => row.id === picked);
    const next = at < 0 ? 0 : Math.min(shown.length - 1, Math.max(0, at + by));
    const row = shown[next];
    if (!row) return;
    select(row);
    virtual.scrollToIndex(next, { align: "auto" });
  };

  const selected = shown.find((row) => row.id === picked);
  const width = table.getTotalSize();

  return <div className="grid">
    {/* Only once there is something to put in it. An empty formula bar saying "select a row"
        is a line of chrome explaining a thing the sheet underneath already makes obvious. */}
    {detail && selected && <div className="grid-formula">{detail(selected.original)}</div>}

    <div className="grid-scroll" ref={scroller} tabIndex={0} role="grid"
         onKeyDown={(event) => {
           if (event.key === "ArrowDown") { event.preventDefault(); move(1); }
           else if (event.key === "ArrowUp") { event.preventDefault(); move(-1); }
           else if (event.key === "Escape") select(undefined);
         }}>
      <div className="grid-sheet" style={{ width: width + GUTTER }}>
        {table.getHeaderGroups().map((group) => <div className="grid-head" key={group.id} role="row">
          <div className="grid-cell grid-gutter" role="columnheader" />
          {group.headers.map((header) => {
            const sorted = header.column.getIsSorted();
            return <div key={header.id} className="grid-cell grid-th" role="columnheader"
                        aria-sort={sorted === "asc" ? "ascending" : sorted === "desc" ? "descending" : "none"}
                        style={{ width: header.getSize() }}>
              <button onClick={header.column.getToggleSortingHandler()}
                      title={`Sort by ${header.column.id}`}>
                <span>{flexRender(header.column.columnDef.header, header.getContext())}</span>
                {sorted === "asc" ? <ArrowUp size={11} /> : sorted === "desc" ? <ArrowDown size={11} /> : null}
              </button>
              {/* The drag strip between two columns. `touchAction:none` because without it a
                  touch drag scrolls the sheet instead of resizing the column; `stopPropagation`
                  on the click because the whole header is the sort button underneath, and
                  letting the mouseup through sorts the column somebody just resized. */}
              <span className="grid-resize" style={{ touchAction: "none" }}
                    onMouseDown={header.getResizeHandler()}
                    onTouchStart={header.getResizeHandler()}
                    onClick={(event) => event.stopPropagation()}
                    onDoubleClick={(event) => { event.stopPropagation(); header.column.resetSize(); }} />
            </div>;
          })}
        </div>)}

        <div className="grid-body" style={{ height: virtual.getTotalSize() }}>
          {virtual.getVirtualItems().map((item) => {
            const row = shown[item.index];
            const extra = rowClass?.(row.original);
            return <div key={row.id} role="row"
                        className={`grid-row${extra ? ` ${extra}` : ""}${row.id === picked ? " on" : ""}`}
                        style={{ height: item.size, transform: `translateY(${item.start}px)` }}
                        onClick={() => select(row)}>
              <div className="grid-cell grid-gutter">{item.index + 1}</div>
              {row.getVisibleCells().map((cell) => <div key={cell.id} role="gridcell"
                    className="grid-cell" style={{ width: cell.column.getSize() }}>
                {flexRender(cell.column.columnDef.cell, cell.getContext())}
              </div>)}
            </div>;
          })}
        </div>
      </div>

      {shown.length === 0 && <p className="empty">{empty ?? "Nothing to show."}</p>}
    </div>

    <div className="grid-status">
      <span>{shown.length.toLocaleString()} of {rows.length.toLocaleString()} rows</span>
      {status}
      <button className="link" onClick={() => void copy(shown.map((row) =>
        row.getVisibleCells().map((cell) => cell.getValue())))}>
        <Clipboard size={12} /> Copy as CSV
      </button>
    </div>
  </div>;
}

/** The numbered column down the left. Fixed rather than measured: it is three or four digits
 *  and a border, and letting it size to content would make it jump as the sheet scrolls. */
const GUTTER = 46;

/** What is on screen, in the order it is on screen, as something a spreadsheet will open.
 *
 *  Values rather than rendered cells: a cell may be an icon or a coloured badge, and none of
 *  that is what somebody pasting into Excel wants in the column. */
async function copy(values: unknown[][]) {
  const csv = values.map((row) => row.map(field).join(",")).join("\n");
  try {
    await navigator.clipboard.writeText(csv);
    toast.success(`${values.length.toLocaleString()} rows copied`);
  } catch (error) {
    toast.error(`Could not copy: ${String(error)}`);
  }
}

/** RFC 4180: quote anything holding a comma, a quote or a newline, and double the quotes
 *  inside it. A log line contains all three often enough that skipping this produces a file
 *  that opens with the columns shifted. */
function field(value: unknown): string {
  const text = value === null || value === undefined ? "" : String(value);
  return /[",\n\r]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
}
