// Parsed independently from the application under review. No host names or calls
// are resolved from the expression. Every intermediate result must be finite.
function calculate(expr: string, rows: number[][], index?: number): number {
  type Formula = (row?: number[]) => number;
  function fail(reason: string): never {
    throw new Error("Invalid formula: " + reason);
  }
  function finite(value: number): number {
    return Number.isFinite(value) ? value : fail("non-finite value");
  }
  if (typeof expr !== "string" || expr.length > 1024) fail("expression length");
  if (!Array.isArray(rows) || rows.length > 10000) fail("row count");
  if (index !== undefined && (!Number.isInteger(index) || index < 0 || index >= rows.length)) {
    fail("row index");
  }
  for (const row of rows) {
    if (!Array.isArray(row) || !row.length || row.length > 64) fail("row width");
    for (const value of row) finite(value);
    const flag = row[row.length - 1];
    if (flag !== 0 && flag !== 1) fail("invalid x");
  }

  // Sticky matching prevents skipping malformed input between valid tokens.
  const scan = /\s+|[a-z]+|(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)|[-+*/(),]/y;
  const tokens: string[] = [];
  while (scan.lastIndex < expr.length) {
    const match = scan.exec(expr);
    if (!match) fail("unknown character");
    if (!/^\s/.test(match[0])) tokens.push(match[0]);
    if (tokens.length > 256) fail("too many tokens");
  }
  let pos = 0;
  function expectToken(token: string): void {
    if (tokens[pos++] !== token) fail("expected " + token);
  }
  function aggregate(name: string, term: Formula): number {
    if (!rows.length && name !== "sum") fail("empty range");
    let result = name === "sum" ? 0 : name === "lowest" ? Infinity : -Infinity;
    for (const row of rows) {
      const value = term(row);
      result = name === "sum" ? finite(result + value)
        : name === "lowest" ? Math.min(result, value) : Math.max(result, value);
    }
    return finite(result);
  }

  // Each operator consumes its right operand at a higher precedence so that
  // subtraction and division associate to the left.
  function parse(depth: number, inAggregate: boolean, precedence = 0): Formula {
    if (depth > 32) fail("too deep");
    const token = tokens[pos++];
    if (!token) fail("missing operand");
    let left: Formula;
    if (token === "+" || token === "-") {
      const term = parse(depth + 1, inAggregate, 3);
      left = token === "-" ? row => -term(row) : term;
    } else if (token === "(") {
      left = parse(depth + 1, inAggregate);
      expectToken(")");
    } else if (/^[0-9.]/.test(token)) {
      const value = finite(Number(token));
      left = () => value;
    } else if (/^[a-fx]$/.test(token)) {
      if (!inAggregate && index === undefined) fail("variable outside row");
      const col = token.charCodeAt(0) - 97;
      left = row => {
        if (!row) fail("missing row");
        if (token !== "x" && col >= row.length - 1) fail("missing column " + token);
        return finite(row[token === "x" ? row.length - 1 : col]!);
      };
    } else {
      expectToken("(");
      const isAggregate = token === "sum" || token === "lowest" || token === "highest";
      if (inAggregate && isAggregate) fail("nested aggregation");
      const first = parse(depth + 1, inAggregate || isAggregate);
      if (isAggregate) {
        left = () => aggregate(token, first);
      } else if (token === "min" || token === "max") {
        expectToken(",");
        const terms = [first, parse(depth + 1, inAggregate)];
        while (tokens[pos] === ",") {
          pos++;
          terms.push(parse(depth + 1, inAggregate));
        }
        const op = token === "min" ? Math.min : Math.max;
        left = row => op(...terms.map(term => term(row)));
      } else {
        const op = token === "abs" ? Math.abs : token === "ceil" ? Math.ceil
          : token === "floor" ? Math.floor : token === "round" ? Math.round
          : fail("unknown function");
        left = row => op(first(row));
      }
      expectToken(")");
    }
    for (;;) {
      const op = tokens[pos];
      const rank = op === "+" || op === "-" ? 1 : op === "*" || op === "/" ? 2 : 0;
      if (rank <= precedence) return left;
      pos++;
      const lhs = left;
      const rhs = parse(depth + 1, inAggregate, rank);
      left = row => {
        const a = lhs(row), b = rhs(row);
        return finite(op === "+" ? a + b : op === "-" ? a - b : op === "*" ? a * b : a / b);
      };
    }
  }

  const formula = parse(0, false);
  if (pos !== tokens.length) fail("extra tokens");
  return finite(formula(index === undefined ? undefined : rows[index]));
}
