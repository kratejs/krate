import './table.css';
import type { NativeTableProps, NativeTablePartProps, NativeTdProps, NativeThProps } from '../native';

/** Every attribute of `<table>`; `class` and the others go on that element. */
export type TableProps = NativeTableProps;

export function Table(props: TableProps) {
  const { class: cls, className, children, ...rest } = props;
  return (
    <div class="krate-table-wrap">
      <table {...rest} class={"krate-table" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</table>
    </div>
  );
}

/** @deprecated Use `Table.Header` instead. */
export function TableHeader(props: NativeTablePartProps) {
  const { class: cls, className, children, ...rest } = props;
  return <thead {...rest} class={"krate-table-header" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</thead>;
}

/** @deprecated Use `Table.Body` instead. */
export function TableBody(props: NativeTablePartProps) {
  const { class: cls, className, children, ...rest } = props;
  return <tbody {...rest} class={"krate-table-body" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</tbody>;
}

/** @deprecated Use `Table.Footer` instead. */
export function TableFooter(props: NativeTablePartProps) {
  const { class: cls, className, children, ...rest } = props;
  return <tfoot {...rest} class={"krate-table-footer" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</tfoot>;
}

/** @deprecated Use `Table.Row` instead. */
export function TableRow(props: NativeTablePartProps) {
  const { class: cls, className, children, ...rest } = props;
  return <tr {...rest} class={"krate-table-row" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</tr>;
}

/** @deprecated Use `Table.Head` instead. */
export function TableHead(props: NativeThProps) {
  const { class: cls, className, children, ...rest } = props;
  return <th scope="col" {...rest} class={"krate-table-head" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</th>;
}

/** @deprecated Use `Table.Cell` instead. */
export function TableCell(props: NativeTdProps) {
  const { class: cls, className, children, ...rest } = props;
  return <td {...rest} class={"krate-table-cell" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</td>;
}

/** @deprecated Use `Table.Caption` instead. */
export function TableCaption(props: NativeTablePartProps) {
  const { class: cls, className, children, ...rest } = props;
  return <caption {...rest} class={"krate-table-caption" + (cls ? " " + cls : "") + (className ? " " + className : "")}>{children}</caption>;
}

export interface Table {
  Header: typeof TableHeader;
  Body: typeof TableBody;
  Footer: typeof TableFooter;
  Row: typeof TableRow;
  Head: typeof TableHead;
  Cell: typeof TableCell;
  Caption: typeof TableCaption;
}

Table.Header = TableHeader;
Table.Body = TableBody;
Table.Footer = TableFooter;
Table.Row = TableRow;
Table.Head = TableHead;
Table.Cell = TableCell;
Table.Caption = TableCaption;
