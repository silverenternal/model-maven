const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const shape = value => object(value) ? Object.fromEntries(Object.keys(value).sort().map(key => [key, shape(value[key])]))
  : Array.isArray(value) ? value.map(shape) : value;
const equal = (a, b) => JSON.stringify(shape(a)) === JSON.stringify(shape(b));

function record(graph, operation) {
  if (operation.action === "update_graph") return graph;
  if (operation.action === "update_node") return graph.nodes?.find(node => node.id === operation.id);
  if (operation.action === "update_definition") return graph.definitions?.find(definition => definition.id === operation.id);
  return null;
}

export function reconcileEdit(prior, current, operations, decisions = {}) {
  const conflicts = [];
  function merge(base, live, wanted, path) {
    if (equal(base, wanted)) return live;
    if (equal(base, live) || equal(live, wanted)) return wanted;
    if (object(base) && object(live) && object(wanted)) {
      const keys = new Set([...Object.keys(base), ...Object.keys(live), ...Object.keys(wanted)]);
      return Object.fromEntries([...keys].flatMap(key => {
        const value = merge(base[key], live[key], wanted[key], [...path, key]);
        return value === undefined ? [] : [[key, value]];
      }));
    }
    const id = JSON.stringify(path);
    conflicts.push({ id, label: path.join(" · "), live, wanted });
    return decisions[id] === "local" ? wanted : live;
  }

  const resolved = operations.flatMap(operation => {
    if (!operation.changes) return [operation];
    const before = record(prior, operation), latest = record(current, operation);
    if (!before || !latest) {
      conflicts.push({ id: operation.id, label: operation.id, missing: true });
      return [];
    }
    const changes = Object.fromEntries(Object.entries(operation.changes).flatMap(([key, value]) => {
      const result = merge(before[key], latest[key], value, [operation.id || "model", key]);
      return equal(result, latest[key]) ? [] : [[key, result]];
    }));
    return Object.keys(changes).length ? [{ ...operation, changes }] : [];
  });
  return { conflicts, operations: resolved };
}
