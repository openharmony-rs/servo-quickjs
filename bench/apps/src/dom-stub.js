// Minimal DOM for the startup workloads: just what react-dom, Vue's runtime-dom and the component
// libraries touch while mounting and updating. Plain JS, no host objects, so it costs the same
// kind of work in every engine. Events are only recorded, never dispatched.
(function (g) {
  "use strict";

  var HTML_NS = "http://www.w3.org/1999/xhtml";
  var SVG_NS = "http://www.w3.org/2000/svg";

  function EventTarget() {}
  EventTarget.prototype.addEventListener = function (type, fn, opts) {
    var l = this.__listeners || (this.__listeners = []);
    l.push(type);
  };
  EventTarget.prototype.removeEventListener = function (type, fn, opts) {
    var l = this.__listeners;
    if (!l) return;
    var i = l.indexOf(type);
    if (i >= 0) l.splice(i, 1);
  };
  EventTarget.prototype.dispatchEvent = function () {
    return true;
  };

  function Node() {}
  Node.prototype = Object.create(EventTarget.prototype);
  Node.prototype.constructor = Node;
  Node.ELEMENT_NODE = 1;
  Node.TEXT_NODE = 3;
  Node.COMMENT_NODE = 8;
  Node.DOCUMENT_NODE = 9;
  Node.DOCUMENT_FRAGMENT_NODE = 11;

  function initNode(n, type, name, doc) {
    n.nodeType = type;
    n.nodeName = name;
    n.ownerDocument = doc;
    n.parentNode = null;
    n.firstChild = null;
    n.lastChild = null;
    n.previousSibling = null;
    n.nextSibling = null;
  }

  function unlink(child) {
    var p = child.parentNode;
    if (!p) return;
    if (child.previousSibling) child.previousSibling.nextSibling = child.nextSibling;
    else p.firstChild = child.nextSibling;
    if (child.nextSibling) child.nextSibling.previousSibling = child.previousSibling;
    else p.lastChild = child.previousSibling;
    child.parentNode = null;
    child.previousSibling = null;
    child.nextSibling = null;
  }

  function link(parent, child, before) {
    child.parentNode = parent;
    if (before) {
      child.previousSibling = before.previousSibling;
      child.nextSibling = before;
      if (before.previousSibling) before.previousSibling.nextSibling = child;
      else parent.firstChild = child;
      before.previousSibling = child;
    } else {
      child.previousSibling = parent.lastChild;
      child.nextSibling = null;
      if (parent.lastChild) parent.lastChild.nextSibling = child;
      else parent.firstChild = child;
      parent.lastChild = child;
    }
  }

  Node.prototype.insertBefore = function (child, before) {
    if (before === undefined) before = null;
    if (before && before.parentNode !== this) throw new Error("insertBefore: reference is not a child");
    if (child.nodeType === 11) {
      var c;
      while ((c = child.firstChild)) {
        unlink(c);
        link(this, c, before);
      }
      return child;
    }
    if (child === before) return child;
    unlink(child);
    link(this, child, before);
    return child;
  };
  Node.prototype.appendChild = function (child) {
    return this.insertBefore(child, null);
  };
  Node.prototype.removeChild = function (child) {
    if (child.parentNode !== this) throw new Error("removeChild: not a child");
    unlink(child);
    return child;
  };
  Node.prototype.replaceChild = function (child, old) {
    this.insertBefore(child, old);
    return this.removeChild(old);
  };
  Node.prototype.remove = function () {
    if (this.parentNode) unlink(this);
  };
  function toNode(doc, x) {
    return typeof x === "object" && x !== null ? x : doc.createTextNode("" + x);
  }
  Node.prototype.before = function () {
    var p = this.parentNode;
    for (var i = 0; i < arguments.length; i++) p.insertBefore(toNode(this.ownerDocument, arguments[i]), this);
  };
  Node.prototype.after = function () {
    var p = this.parentNode, ref = this.nextSibling;
    for (var i = 0; i < arguments.length; i++) p.insertBefore(toNode(this.ownerDocument, arguments[i]), ref);
  };
  Node.prototype.replaceWith = function (n) {
    this.parentNode.replaceChild(toNode(this.ownerDocument, n), this);
  };
  Node.prototype.append = function () {
    for (var i = 0; i < arguments.length; i++) this.appendChild(toNode(this.ownerDocument || this, arguments[i]));
  };
  Node.prototype.prepend = function () {
    var ref = this.firstChild;
    for (var i = 0; i < arguments.length; i++) this.insertBefore(toNode(this.ownerDocument || this, arguments[i]), ref);
  };
  Node.prototype.hasChildNodes = function () {
    return this.firstChild !== null;
  };
  Node.prototype.contains = function (n) {
    while (n) {
      if (n === this) return true;
      n = n.parentNode;
    }
    return false;
  };
  Node.prototype.getRootNode = function () {
    var n = this;
    while (n.parentNode) n = n.parentNode;
    return n;
  };
  Node.prototype.cloneNode = function (deep) {
    var c = this.__cloneShallow();
    if (deep) for (var k = this.firstChild; k; k = k.nextSibling) c.appendChild(k.cloneNode(true));
    return c;
  };
  Object.defineProperty(Node.prototype, "childNodes", {
    get: function () {
      var a = [];
      for (var c = this.firstChild; c; c = c.nextSibling) a.push(c);
      return a;
    },
  });
  Object.defineProperty(Node.prototype, "parentElement", {
    get: function () {
      var p = this.parentNode;
      return p && p.nodeType === 1 ? p : null;
    },
  });
  Object.defineProperty(Node.prototype, "isConnected", {
    get: function () {
      return this.getRootNode().nodeType === 9;
    },
  });
  Object.defineProperty(Node.prototype, "textContent", {
    get: function () {
      if (this.nodeType === 3 || this.nodeType === 8) return this.data;
      var s = "";
      for (var c = this.firstChild; c; c = c.nextSibling) if (c.nodeType !== 8) s += c.textContent;
      return s;
    },
    set: function (v) {
      if (this.nodeType === 3 || this.nodeType === 8) {
        this.data = v == null ? "" : "" + v;
        return;
      }
      var c;
      while ((c = this.firstChild)) unlink(c);
      if (v != null && v !== "") this.appendChild(this.ownerDocument.createTextNode("" + v));
    },
  });

  function CharacterData() {}
  CharacterData.prototype = Object.create(Node.prototype);
  CharacterData.prototype.constructor = CharacterData;
  Object.defineProperty(CharacterData.prototype, "nodeValue", {
    get: function () {
      return this.data;
    },
    set: function (v) {
      this.data = v == null ? "" : "" + v;
    },
  });
  Object.defineProperty(CharacterData.prototype, "length", {
    get: function () {
      return this.data.length;
    },
  });

  function Text(doc, data) {
    initNode(this, 3, "#text", doc);
    this.data = data;
  }
  Text.prototype = Object.create(CharacterData.prototype);
  Text.prototype.constructor = Text;
  Text.prototype.__cloneShallow = function () {
    return new Text(this.ownerDocument, this.data);
  };

  function Comment(doc, data) {
    initNode(this, 8, "#comment", doc);
    this.data = data;
  }
  Comment.prototype = Object.create(CharacterData.prototype);
  Comment.prototype.constructor = Comment;
  Comment.prototype.__cloneShallow = function () {
    return new Comment(this.ownerDocument, this.data);
  };

  function DocumentFragment(doc) {
    initNode(this, 11, "#document-fragment", doc);
  }
  DocumentFragment.prototype = Object.create(Node.prototype);
  DocumentFragment.prototype.constructor = DocumentFragment;
  DocumentFragment.prototype.__cloneShallow = function () {
    return new DocumentFragment(this.ownerDocument);
  };

  // CSSStyleDeclaration: properties are plain own properties in camelCase (as React and Vue assign
  // them); setProperty takes the hyphenated name.
  function CSSStyleDeclaration() {}
  // Known properties exist (as empty strings) on the prototype, as in a browser, so that `name in
  // style` checks (Vue's autoPrefix) find them.
  ("display position top left right bottom width height minWidth minHeight maxWidth maxHeight margin marginTop " +
    "marginRight marginBottom marginLeft padding paddingTop paddingRight paddingBottom paddingLeft color " +
    "backgroundColor background border borderColor borderRadius borderWidth boxShadow opacity overflow " +
    "overflowX overflowY zIndex fontSize fontWeight fontFamily lineHeight textAlign textDecoration " +
    "whiteSpace cursor transform transition animation flex flexDirection flexWrap flexGrow flexShrink " +
    "flexBasis alignItems justifyContent gap gridTemplateColumns visibility pointerEvents boxSizing " +
    "verticalAlign userSelect outline fill stroke cssFloat")
    .split(" ")
    .forEach(function (p) {
      CSSStyleDeclaration.prototype[p] = "";
    });
  function camel(name) {
    if (name.indexOf("--") === 0) return name;
    return name.replace(/-([a-z])/g, function (m, c) {
      return c.toUpperCase();
    });
  }
  function hyphen(name) {
    if (name.indexOf("--") === 0) return name;
    return name.replace(/[A-Z]/g, function (c) {
      return "-" + c.toLowerCase();
    });
  }
  CSSStyleDeclaration.prototype.setProperty = function (name, value, prio) {
    this[camel(name)] = value == null ? "" : "" + value;
  };
  CSSStyleDeclaration.prototype.removeProperty = function (name) {
    var k = camel(name), old = this[k];
    delete this[k];
    return old === undefined ? "" : old;
  };
  CSSStyleDeclaration.prototype.getPropertyValue = function (name) {
    var v = this[camel(name)];
    return v === undefined ? "" : v;
  };
  Object.defineProperty(CSSStyleDeclaration.prototype, "cssText", {
    get: function () {
      var s = "";
      for (var k in this) {
        if (!Object.prototype.hasOwnProperty.call(this, k)) continue;
        var v = this[k];
        if (v === "" || v == null) continue;
        s += hyphen(k) + ": " + v + "; ";
      }
      return s.trim();
    },
    set: function (text) {
      for (var k in this) if (Object.prototype.hasOwnProperty.call(this, k)) delete this[k];
      var parts = ("" + text).split(";");
      for (var i = 0; i < parts.length; i++) {
        var p = parts[i], c = p.indexOf(":");
        if (c > 0) this.setProperty(p.slice(0, c).trim(), p.slice(c + 1).trim());
      }
    },
  });

  function Element() {}
  Element.prototype = Object.create(Node.prototype);
  Element.prototype.constructor = Element;
  function initElement(el, doc, ns, name) {
    var local = ns === HTML_NS ? name.toLowerCase() : name;
    initNode(el, 1, ns === HTML_NS ? local.toUpperCase() : name, doc);
    el.namespaceURI = ns;
    el.localName = local;
    el.tagName = el.nodeName;
    el.__attrs = new Map();
    el.style = new CSSStyleDeclaration();
  }
  Element.prototype.__cloneShallow = function () {
    var c = this.ownerDocument.createElementNS(this.namespaceURI, this.localName);
    this.__attrs.forEach(function (v, k) {
      c.setAttribute(k, v);
    });
    return c;
  };
  Element.prototype.setAttribute = function (name, value) {
    name = "" + name;
    if (this.namespaceURI === HTML_NS) name = name.toLowerCase();
    value = "" + value;
    if (name === "style") {
      this.style.cssText = value;
      return;
    }
    this.__attrs.set(name, value);
  };
  Element.prototype.setAttributeNS = function (ns, name, value) {
    this.setAttribute(name, value);
  };
  Element.prototype.getAttribute = function (name) {
    if (this.namespaceURI === HTML_NS) name = ("" + name).toLowerCase();
    if (name === "style") return this.style.cssText || null;
    var v = this.__attrs.get(name);
    return v === undefined ? null : v;
  };
  Element.prototype.getAttributeNS = function (ns, name) {
    return this.getAttribute(name);
  };
  Element.prototype.hasAttribute = function (name) {
    if (this.namespaceURI === HTML_NS) name = ("" + name).toLowerCase();
    return this.__attrs.has(name);
  };
  Element.prototype.removeAttribute = function (name) {
    if (this.namespaceURI === HTML_NS) name = ("" + name).toLowerCase();
    if (name === "style") {
      this.style.cssText = "";
      return;
    }
    this.__attrs.delete(name);
  };
  Element.prototype.removeAttributeNS = function (ns, name) {
    this.removeAttribute(name);
  };
  Object.defineProperty(Element.prototype, "attributes", {
    get: function () {
      var a = [];
      this.__attrs.forEach(function (v, k) {
        a.push({ name: k, value: v });
      });
      return a;
    },
  });
  function reflect(proto, prop, attr) {
    Object.defineProperty(proto, prop, {
      get: function () {
        var v = this.getAttribute(attr);
        return v === null ? "" : v;
      },
      set: function (v) {
        this.setAttribute(attr, v);
      },
      configurable: true,
    });
  }
  reflect(Element.prototype, "className", "class");
  reflect(Element.prototype, "id", "id");
  Object.defineProperty(Element.prototype, "children", {
    get: function () {
      var a = [];
      for (var c = this.firstChild; c; c = c.nextSibling) if (c.nodeType === 1) a.push(c);
      return a;
    },
  });
  Object.defineProperty(Element.prototype, "firstElementChild", {
    get: function () {
      for (var c = this.firstChild; c; c = c.nextSibling) if (c.nodeType === 1) return c;
      return null;
    },
  });
  Object.defineProperty(Element.prototype, "nextElementSibling", {
    get: function () {
      for (var c = this.nextSibling; c; c = c.nextSibling) if (c.nodeType === 1) return c;
      return null;
    },
  });
  function DOMTokenList(el) {
    this.el = el;
  }
  DOMTokenList.prototype.__list = function () {
    var c = this.el.getAttribute("class");
    return c ? c.split(/\s+/).filter(Boolean) : [];
  };
  DOMTokenList.prototype.contains = function (t) {
    return this.__list().indexOf(t) >= 0;
  };
  DOMTokenList.prototype.add = function () {
    var l = this.__list();
    for (var i = 0; i < arguments.length; i++) if (l.indexOf(arguments[i]) < 0) l.push(arguments[i]);
    this.el.setAttribute("class", l.join(" "));
  };
  DOMTokenList.prototype.remove = function () {
    var l = this.__list(), r = Array.prototype.slice.call(arguments);
    this.el.setAttribute("class", l.filter(function (t) { return r.indexOf(t) < 0; }).join(" "));
  };
  DOMTokenList.prototype.toggle = function (t, force) {
    var has = this.contains(t);
    if (force === undefined) force = !has;
    if (force && !has) this.add(t);
    else if (!force && has) this.remove(t);
    return force;
  };
  DOMTokenList.prototype.item = function (i) {
    return this.__list()[i] || null;
  };
  Object.defineProperty(DOMTokenList.prototype, "length", {
    get: function () {
      return this.__list().length;
    },
  });
  DOMTokenList.prototype[Symbol.iterator] = function () {
    return this.__list()[Symbol.iterator]();
  };
  Object.defineProperty(Element.prototype, "classList", {
    get: function () {
      return new DOMTokenList(this);
    },
  });
  ["offsetWidth", "offsetHeight", "offsetTop", "offsetLeft", "clientWidth", "clientHeight", "scrollWidth", "scrollHeight"].forEach(function (p) {
    Object.defineProperty(Element.prototype, p, {
      get: function () {
        return 0;
      },
    });
  });
  Element.prototype.scrollTop = 0;
  Element.prototype.scrollLeft = 0;
  Element.prototype.focus = function () {
    this.ownerDocument.activeElement = this;
  };
  Element.prototype.blur = function () {
    if (this.ownerDocument.activeElement === this) this.ownerDocument.activeElement = this.ownerDocument.body;
  };
  Element.prototype.getBoundingClientRect = function () {
    return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 };
  };
  Element.prototype.getElementsByTagName = function (name) {
    name = name.toLowerCase();
    var out = [];
    (function walk(n) {
      for (var c = n.firstChild; c; c = c.nextSibling) {
        if (c.nodeType !== 1) continue;
        if (name === "*" || c.localName === name) out.push(c);
        walk(c);
      }
    })(this);
    return out;
  };
  // Only the selector forms the libraries use while mounting: "tag", "#id", "[attr]", "tag[attr]".
  Element.prototype.querySelectorAll = function (sel) {
    var m = /^([a-zA-Z0-9-]*|\*)?(?:#([\w-]+))?(?:\[([\w-]+)(?:="?([^"\]]*)"?)?\])?$/.exec(sel.trim());
    if (!m) return [];
    var tag = m[1] ? m[1].toLowerCase() : "", id = m[2], attr = m[3], val = m[4];
    return this.getElementsByTagName("*").filter(function (e) {
      if (tag && tag !== "*" && e.localName !== tag) return false;
      if (id && e.getAttribute("id") !== id) return false;
      if (attr && !e.hasAttribute(attr)) return false;
      if (attr && val !== undefined && e.getAttribute(attr) !== val) return false;
      return true;
    });
  };
  Element.prototype.querySelector = function (sel) {
    return this.querySelectorAll(sel)[0] || null;
  };
  Element.prototype.matches = function () {
    return false;
  };
  Element.prototype.closest = function () {
    return null;
  };

  function HTMLElement() {}
  HTMLElement.prototype = Object.create(Element.prototype);
  HTMLElement.prototype.constructor = HTMLElement;
  reflect(HTMLElement.prototype, "title", "title");
  reflect(HTMLElement.prototype, "lang", "lang");
  Object.defineProperty(HTMLElement.prototype, "innerHTML", {
    get: function () {
      return serializeChildren(this);
    },
    set: function (html) {
      var target = this.content || this, c;
      while ((c = target.firstChild)) unlink(c);
      parseInto(target, "" + html);
    },
  });

  function SVGElement() {}
  SVGElement.prototype = Object.create(Element.prototype);
  SVGElement.prototype.constructor = SVGElement;

  function HTMLInputElement() {}
  HTMLInputElement.prototype = Object.create(HTMLElement.prototype);
  HTMLInputElement.prototype.constructor = HTMLInputElement;
  Object.defineProperties(HTMLInputElement.prototype, {
    value: {
      get: function () {
        return this.__value !== undefined ? this.__value : this.getAttribute("value") || "";
      },
      set: function (v) {
        this.__value = v == null ? "" : "" + v;
      },
      configurable: true,
    },
    defaultValue: {
      get: function () {
        return this.getAttribute("value") || "";
      },
      set: function (v) {
        this.setAttribute("value", v);
      },
      configurable: true,
    },
    checked: {
      get: function () {
        return this.__checked !== undefined ? this.__checked : this.hasAttribute("checked");
      },
      set: function (v) {
        this.__checked = !!v;
      },
      configurable: true,
    },
    defaultChecked: {
      get: function () {
        return this.hasAttribute("checked");
      },
      set: function (v) {
        if (v) this.setAttribute("checked", "");
        else this.removeAttribute("checked");
      },
      configurable: true,
    },
    type: {
      get: function () {
        return (this.getAttribute("type") || "text").toLowerCase();
      },
      set: function (v) {
        this.setAttribute("type", v);
      },
      configurable: true,
    },
  });
  reflect(HTMLInputElement.prototype, "name", "name");
  reflect(HTMLInputElement.prototype, "placeholder", "placeholder");

  function HTMLTextAreaElement() {}
  HTMLTextAreaElement.prototype = Object.create(HTMLElement.prototype);
  HTMLTextAreaElement.prototype.constructor = HTMLTextAreaElement;
  Object.defineProperties(HTMLTextAreaElement.prototype, {
    value: {
      get: function () {
        return this.__value !== undefined ? this.__value : this.textContent;
      },
      set: function (v) {
        this.__value = v == null ? "" : "" + v;
      },
      configurable: true,
    },
    defaultValue: {
      get: function () {
        return this.textContent;
      },
      set: function (v) {
        this.textContent = v;
      },
      configurable: true,
    },
  });

  function HTMLOptionElement() {}
  HTMLOptionElement.prototype = Object.create(HTMLElement.prototype);
  HTMLOptionElement.prototype.constructor = HTMLOptionElement;
  Object.defineProperty(HTMLOptionElement.prototype, "value", {
    get: function () {
      var v = this.getAttribute("value");
      return v === null ? this.textContent : v;
    },
    set: function (v) {
      this.setAttribute("value", v);
    },
    configurable: true,
  });
  HTMLOptionElement.prototype.selected = false;
  HTMLOptionElement.prototype.defaultSelected = false;
  HTMLOptionElement.prototype.disabled = false;

  function HTMLSelectElement() {}
  HTMLSelectElement.prototype = Object.create(HTMLElement.prototype);
  HTMLSelectElement.prototype.constructor = HTMLSelectElement;
  HTMLSelectElement.prototype.multiple = false;
  Object.defineProperty(HTMLSelectElement.prototype, "options", {
    get: function () {
      return this.getElementsByTagName("option");
    },
  });
  Object.defineProperty(HTMLSelectElement.prototype, "value", {
    get: function () {
      var o = this.options;
      for (var i = 0; i < o.length; i++) if (o[i].selected) return o[i].value;
      return o.length ? o[0].value : "";
    },
    set: function (v) {
      var o = this.options;
      for (var i = 0; i < o.length; i++) o[i].selected = o[i].value === "" + v;
    },
    configurable: true,
  });
  Object.defineProperty(HTMLSelectElement.prototype, "selectedIndex", {
    get: function () {
      var o = this.options;
      for (var i = 0; i < o.length; i++) if (o[i].selected) return i;
      return o.length ? 0 : -1;
    },
    set: function (idx) {
      var o = this.options;
      for (var i = 0; i < o.length; i++) o[i].selected = i === idx;
    },
  });

  function HTMLTemplateElement() {}
  HTMLTemplateElement.prototype = Object.create(HTMLElement.prototype);
  HTMLTemplateElement.prototype.constructor = HTMLTemplateElement;

  function HTMLIFrameElement() {}
  HTMLIFrameElement.prototype = Object.create(HTMLElement.prototype);
  HTMLIFrameElement.prototype.constructor = HTMLIFrameElement;

  var ctorByTag = {
    input: HTMLInputElement,
    textarea: HTMLTextAreaElement,
    option: HTMLOptionElement,
    select: HTMLSelectElement,
    template: HTMLTemplateElement,
    iframe: HTMLIFrameElement,
  };

  function Document() {
    initNode(this, 9, "#document", null);
    this.documentElement = this.createElement("html");
    this.head = this.createElement("head");
    this.body = this.createElement("body");
    this.appendChild(this.documentElement);
    this.documentElement.appendChild(this.head);
    this.documentElement.appendChild(this.body);
    this.activeElement = this.body;
    this.readyState = "complete";
    this.visibilityState = "visible";
    this.hidden = false;
    this.cookie = "";
  }
  Document.prototype = Object.create(Node.prototype);
  Document.prototype.constructor = Document;
  Document.prototype.createElementNS = function (ns, name) {
    var el;
    if (ns === HTML_NS || ns == null) {
      var lower = ("" + name).toLowerCase();
      el = Object.create((ctorByTag[lower] || HTMLElement).prototype);
      initElement(el, this, HTML_NS, lower);
      if (lower === "template") el.content = new DocumentFragment(this);
    } else {
      el = Object.create(SVGElement.prototype);
      initElement(el, this, ns, "" + name);
    }
    return el;
  };
  Document.prototype.createElement = function (name) {
    return this.createElementNS(HTML_NS, name);
  };
  Document.prototype.createTextNode = function (data) {
    return new Text(this, "" + data);
  };
  Document.prototype.createComment = function (data) {
    return new Comment(this, "" + data);
  };
  Document.prototype.createDocumentFragment = function () {
    return new DocumentFragment(this);
  };
  Document.prototype.getElementById = function (id) {
    return this.documentElement.querySelector("#" + id);
  };
  Document.prototype.querySelectorAll = function (sel) {
    return this.documentElement.querySelectorAll(sel);
  };
  Document.prototype.querySelector = function (sel) {
    return this.documentElement.querySelector(sel);
  };
  Document.prototype.getElementsByTagName = function (name) {
    return this.documentElement.getElementsByTagName(name);
  };
  Document.prototype.getSelection = function () {
    return null;
  };
  Document.prototype.hasFocus = function () {
    return true;
  };

  // A small HTML parser for innerHTML of compiler-generated static content (well-formed markup).
  var VOID = { area: 1, base: 1, br: 1, col: 1, embed: 1, hr: 1, img: 1, input: 1, link: 1, meta: 1, source: 1, track: 1, wbr: 1 };
  function decode(s) {
    return s.indexOf("&") < 0
      ? s
      : s.replace(/&(amp|lt|gt|quot|#39|nbsp);/g, function (m, e) {
          return { amp: "&", lt: "<", gt: ">", quot: '"', "#39": "'", nbsp: "\u00a0" }[e];
        });
  }
  function parseInto(root, html) {
    var doc = root.ownerDocument || root;
    var stack = [root], i = 0, n = html.length;
    var tagRe = /<\/?([a-zA-Z][\w:-]*)((?:\s+[^\s=>\/]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+))?)*)\s*(\/?)>|<!--([\s\S]*?)-->/g;
    var attrRe = /([^\s=>\/]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
    var m;
    while (i < n) {
      tagRe.lastIndex = i;
      m = tagRe.exec(html);
      var end = m ? m.index : n;
      var parent = stack[stack.length - 1];
      if (end > i) parent.appendChild(doc.createTextNode(decode(html.slice(i, end))));
      if (!m) break;
      i = tagRe.lastIndex;
      if (m[4] !== undefined) {
        parent.appendChild(doc.createComment(m[4]));
      } else if (m[0][1] === "/") {
        if (stack.length > 1) stack.pop();
      } else {
        var name = m[1];
        var inSvg = name === "svg" || (parent.namespaceURI && parent.namespaceURI !== HTML_NS);
        var el = inSvg ? doc.createElementNS(SVG_NS, name) : doc.createElement(name);
        var a;
        attrRe.lastIndex = 0;
        while ((a = attrRe.exec(m[2]))) {
          var v = a[2] !== undefined ? a[2] : a[3] !== undefined ? a[3] : a[4] !== undefined ? a[4] : "";
          el.setAttribute(a[1], decode(v));
        }
        parent.appendChild(el);
        if (!m[3] && !VOID[name.toLowerCase()]) stack.push(el);
      }
    }
  }

  function escapeText(s) {
    return s.replace(/[&<>]/g, function (c) {
      return c === "&" ? "&amp;" : c === "<" ? "&lt;" : "&gt;";
    });
  }
  function serialize(n) {
    if (n.nodeType === 3) return escapeText(n.data);
    if (n.nodeType === 8) return "<!--" + n.data + "-->";
    if (n.nodeType !== 1) return serializeChildren(n);
    var s = "<" + n.localName;
    var names = [];
    n.__attrs.forEach(function (v, k) {
      names.push(k);
    });
    names.sort();
    for (var i = 0; i < names.length; i++) s += " " + names[i] + '="' + n.__attrs.get(names[i]) + '"';
    var css = n.style.cssText;
    if (css) s += ' style="' + css + '"';
    if (n.localName === "input" || n.localName === "textarea" || n.localName === "select") s += ' .value="' + n.value + '"';
    if (n.localName === "input" && n.checked) s += " .checked";
    if (n.localName === "option" && n.selected) s += " .selected";
    s += ">";
    if (VOID[n.localName]) return s;
    return s + serializeChildren(n) + "</" + n.localName + ">";
  }
  function serializeChildren(n) {
    var s = "";
    for (var c = n.firstChild; c; c = c.nextSibling) s += serialize(c);
    return s;
  }
  function countElements(n) {
    var k = 0;
    for (var c = n.firstChild; c; c = c.nextSibling) if (c.nodeType === 1) k += 1 + countElements(c);
    return k;
  }

  var doc = new Document();
  doc.defaultView = g;

  g.window = g;
  g.self = g;
  g.document = doc;
  g.navigator = { userAgent: "Mozilla/5.0 (DOM stub)", language: "en-US", languages: ["en-US"], platform: "stub" };
  g.location = { href: "about:blank", protocol: "about:", host: "", hostname: "", pathname: "blank", search: "", hash: "", origin: "null" };
  g.EventTarget = EventTarget;
  g.Node = Node;
  g.CharacterData = CharacterData;
  g.Text = Text;
  g.Comment = Comment;
  g.DocumentFragment = DocumentFragment;
  g.Element = Element;
  g.HTMLElement = HTMLElement;
  g.SVGElement = SVGElement;
  g.HTMLInputElement = HTMLInputElement;
  g.HTMLTextAreaElement = HTMLTextAreaElement;
  g.HTMLSelectElement = HTMLSelectElement;
  g.HTMLOptionElement = HTMLOptionElement;
  g.HTMLTemplateElement = HTMLTemplateElement;
  g.HTMLIFrameElement = HTMLIFrameElement;
  g.Document = Document;
  g.CSSStyleDeclaration = CSSStyleDeclaration;
  g.addEventListener = EventTarget.prototype.addEventListener;
  g.removeEventListener = EventTarget.prototype.removeEventListener;
  g.dispatchEvent = EventTarget.prototype.dispatchEvent;
  g.getComputedStyle = function (el) {
    return el.style;
  };
  function Observer(cb) {
    this.cb = cb;
  }
  Observer.prototype.observe = function () {};
  Observer.prototype.unobserve = function () {};
  Observer.prototype.disconnect = function () {};
  Observer.prototype.takeRecords = function () {
    return [];
  };
  g.ResizeObserver = Observer;
  g.MutationObserver = Observer;
  g.IntersectionObserver = Observer;
  g.matchMedia = function (media) {
    return {
      matches: false,
      media: media,
      onchange: null,
      addListener: function () {},
      removeListener: function () {},
      addEventListener: function () {},
      removeEventListener: function () {},
    };
  };
  g.innerWidth = 1280;
  g.innerHeight = 800;
  g.devicePixelRatio = 1;

  // MessageChannel and requestAnimationFrame over the prelude's timer queue. Not installed by
  // default, so that React's scheduler keeps its setTimeout path; the component-library workloads
  // install them after React has initialised, for libraries that use them unconditionally.
  function installExtras() {
    g.requestAnimationFrame = function (cb) {
      return setTimeout(function () {
        cb(performance.now());
      }, 16);
    };
    g.cancelAnimationFrame = function (id) {
      clearTimeout(id);
    };
    function Port() {
      this.onmessage = null;
      this.other = null;
    }
    Port.prototype.postMessage = function (data) {
      var target = this.other;
      setTimeout(function () {
        if (typeof target.onmessage === "function") target.onmessage({ data: data });
      }, 0);
    };
    Port.prototype.start = function () {};
    Port.prototype.close = function () {};
    g.MessageChannel = function MessageChannel() {
      this.port1 = new Port();
      this.port2 = new Port();
      this.port1.other = this.port2;
      this.port2.other = this.port1;
    };
  }

  g.__dom = {
    installExtras: installExtras,
    serialize: serialize,
    serializeChildren: serializeChildren,
    countElements: countElements,
  };
})(globalThis);
