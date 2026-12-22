export interface Widget {
  id: string;
}

export function createWidget(id: string): Widget {
  return { id };
}

export function widgetLabel(widget: Widget): string {
  return `widget:${widget.id}`;
}
