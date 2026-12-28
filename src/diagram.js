// Runs after draw.io's viewer, see diagram.rs. Returns a page of a diagram as
// SVG, or an empty text if that is not possible.
window.drawDiagram = (xml, page) => {
  const container = document.body.appendChild(document.createElement("div"));
  try {
    const file = mxUtils.parseXml(xml).documentElement;
    const pages = file.nodeName === "mxfile" ? file.getElementsByTagName("diagram") : [file];
    let model = pages[page];
    if (model.nodeName === "diagram") model = Editor.parseDiagramNode(model);
    if (model.nodeName !== "mxGraphModel") return "";
    const graph = new Graph(container);
    graph.setEnabled(false);
    new mxCodec(model.ownerDocument).decode(model, graph.getModel());
    const color = model.getAttribute("background");
    // Diagrams are made for paper, so they are not transparent.
    const background = color && color !== "none" ? color : "#ffffff";
    const svg = graph.getSvg(
      background, 1, 4, false, null, true, null, null, null, null, null, "light");
    graph.destroy();
    return new XMLSerializer().serializeToString(svg);
  } catch {
    return "";
  } finally {
    container.remove();
  }
};
