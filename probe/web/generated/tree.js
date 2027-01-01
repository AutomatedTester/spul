// Generated from probe/web/src/tree.ts by `npm run bundle -w probe/web`. Do not edit.
//
// Includes @selenium/atoms, licensed under the Apache License, Version 2.0
// (https://www.apache.org/licenses/LICENSE-2.0; a copy is in
// probe/web/LICENSE.selenium-atoms). Its NOTICE:
//   Copyright 2011-2026 Software Freedom Conservancy
//   Copyright 2004-2011 Selenium committers
"use strict";
var __spulTree = (() => {
  var __defProp = Object.defineProperty;
  var __getOwnPropDesc = Object.getOwnPropertyDescriptor;
  var __getOwnPropNames = Object.getOwnPropertyNames;
  var __hasOwnProp = Object.prototype.hasOwnProperty;
  var __export = (target, all) => {
    for (var name in all)
      __defProp(target, name, { get: all[name], enumerable: true });
  };
  var __copyProps = (to, from, except, desc) => {
    if (from && typeof from === "object" || typeof from === "function") {
      for (let key of __getOwnPropNames(from))
        if (!__hasOwnProp.call(to, key) && key !== except)
          __defProp(to, key, { get: () => from[key], enumerable: !(desc = __getOwnPropDesc(from, key)) || desc.enumerable });
    }
    return to;
  };
  var __toCommonJS = (mod) => __copyProps(__defProp({}, "__esModule", { value: true }), mod);

  // src/tree.ts
  var tree_exports = {};
  __export(tree_exports, {
    applyDiff: () => applyDiff,
    createTreeProbe: () => createTreeProbe,
    diffTrees: () => diffTrees
  });

  // ../../node_modules/@selenium/atoms/dist/typescript/core/attribute.js
  var SPLIT_STYLE_ATTRIBUTE_ON_SEMICOLONS = new RegExp(`[;]+(?=(?:(?:[^"]*"){2})*[^"]*$)(?=(?:(?:[^']*'){2})*[^']*$)(?=(?:[^()]*\\([^()]*\\))*[^()]*$)`);
  function getProperty(element, propertyName) {
    return element[propertyName];
  }

  // ../../node_modules/@selenium/atoms/dist/typescript/core/element.js
  var tagNameDescriptor = null;
  function getTagNameDescriptor() {
    if (tagNameDescriptor === null) {
      tagNameDescriptor = Object.getOwnPropertyDescriptor(Element.prototype, "tagName");
    }
    return tagNameDescriptor;
  }
  function toUpperCaseTag(tagName) {
    return tagName ? tagName.toUpperCase() : void 0;
  }
  function isElement(node, tagName) {
    if (!node || node.nodeType !== 1) {
      return false;
    }
    var asElement = node;
    var descriptor = getTagNameDescriptor();
    var rawTagName = descriptor && typeof descriptor.get === "function" ? descriptor.get.call(asElement) : asElement.tagName;
    var upperTagName = typeof rawTagName === "string" ? rawTagName.toUpperCase() : "";
    var normalizedTagName = toUpperCaseTag(tagName);
    if (upperTagName === "FORM") {
      return !normalizedTagName || normalizedTagName === "FORM";
    }
    return !!upperTagName && (!normalizedTagName || upperTagName === normalizedTagName);
  }

  // ../../node_modules/@selenium/atoms/dist/typescript/core/accessibility/roles.js
  var CONCRETE_ROLES = /* @__PURE__ */ new Set([
    "alert",
    "alertdialog",
    "application",
    "article",
    "banner",
    "blockquote",
    "button",
    "caption",
    "cell",
    "checkbox",
    "code",
    "columnheader",
    "combobox",
    "complementary",
    "contentinfo",
    "definition",
    "deletion",
    "dialog",
    "directory",
    "document",
    "emphasis",
    "feed",
    "figure",
    "form",
    "generic",
    "grid",
    "gridcell",
    "group",
    "heading",
    "img",
    "insertion",
    "link",
    "list",
    "listbox",
    "listitem",
    "log",
    "main",
    "marquee",
    "math",
    "menu",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "meter",
    "navigation",
    "none",
    "note",
    "option",
    "paragraph",
    "presentation",
    "progressbar",
    "radio",
    "radiogroup",
    "region",
    "row",
    "rowgroup",
    "rowheader",
    "scrollbar",
    "search",
    "searchbox",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "strong",
    "subscript",
    "superscript",
    "switch",
    "tab",
    "table",
    "tablist",
    "tabpanel",
    "term",
    "textbox",
    "time",
    "timer",
    "toolbar",
    "tooltip",
    "tree",
    "treegrid",
    "treeitem",
    "graphics-document",
    "graphics-object",
    "graphics-symbol"
  ]);
  var GLOBAL_ARIA_ATTRIBUTES = [
    "aria-atomic",
    "aria-busy",
    "aria-controls",
    "aria-current",
    "aria-describedby",
    "aria-description",
    "aria-details",
    "aria-disabled",
    "aria-dropeffect",
    "aria-errormessage",
    "aria-flowto",
    "aria-grabbed",
    "aria-haspopup",
    "aria-hidden",
    "aria-invalid",
    "aria-keyshortcuts",
    "aria-label",
    "aria-labelledby",
    "aria-live",
    "aria-owns",
    "aria-relevant",
    "aria-roledescription"
  ];
  var NATIVELY_FOCUSABLE = /* @__PURE__ */ new Set(["button", "iframe", "input", "select", "summary", "textarea"]);
  var FRAME_ELEMENTS = /* @__PURE__ */ new Set(["frame", "iframe"]);
  var SECTIONING_CONTENT = /* @__PURE__ */ new Set(["article", "aside", "nav", "section"]);
  var HEADER_FOOTER_SCOPES = /* @__PURE__ */ new Set(["article", "aside", "main", "nav", "section"]);
  var HEADER_FOOTER_SCOPE_ROLES = /* @__PURE__ */ new Set(["article", "complementary", "main", "navigation", "region"]);
  var LIST_PARENTS = /* @__PURE__ */ new Set(["menu", "ol", "ul"]);
  function isPresentational(role) {
    return role === "none" || role === "presentation";
  }
  function explicitRole(element) {
    const attribute2 = element.getAttribute("role");
    if (!attribute2) {
      return null;
    }
    for (const token2 of attribute2.trim().toLowerCase().split(/\s+/)) {
      if (CONCRETE_ROLES.has(token2)) {
        return token2;
      }
    }
    return null;
  }
  function hasGlobalAriaAttribute(element) {
    return GLOBAL_ARIA_ATTRIBUTES.some((name) => element.hasAttribute(name));
  }
  function canTakeFocus(element) {
    const name = element.localName;
    if (NATIVELY_FOCUSABLE.has(name)) {
      if (name === "input" && element.type === "hidden") {
        return false;
      }
      return !("disabled" in element && element.disabled);
    }
    const tabindex = element.getAttribute("tabindex");
    if (tabindex !== null && /^\s*[-+]?\d+\s*$/.test(tabindex)) {
      return true;
    }
    if (name === "a" || name === "area") {
      return element.hasAttribute("href");
    }
    return element.isContentEditable === true;
  }
  function hasAuthorName(element) {
    const label = element.getAttribute("aria-label");
    if (label !== null && label.trim() !== "") {
      return true;
    }
    const labelledBy = element.getAttribute("aria-labelledby");
    if (labelledBy !== null && labelledBy.trim() !== "") {
      const root = element.getRootNode();
      for (const id of labelledBy.trim().split(/\s+/)) {
        const target = root.getElementById(id);
        if (target && hasTextAlternative(target)) {
          return true;
        }
      }
    }
    const title = element.getAttribute("title");
    return title !== null && title.trim() !== "";
  }
  var ALTERNATIVE_ATTRIBUTES = ["aria-label", "alt", "title", "value"];
  function hasTextAlternative(target) {
    if ((target.textContent || "").trim() !== "") {
      return true;
    }
    const elements = [target, ...Array.from(target.querySelectorAll("*"))];
    return elements.some((candidate) => ALTERNATIVE_ATTRIBUTES.some((attribute2) => (candidate.getAttribute(attribute2) || "").trim() !== ""));
  }
  function ownerIsPresentational(owner, lookup) {
    return owner !== null && isPresentational(lookup(owner));
  }
  function hasAncestor(element, names, roles = null) {
    for (let parent = element.parentElement; parent; parent = parent.parentElement) {
      if (names.has(parent.localName)) {
        return true;
      }
      if (roles !== null) {
        const role = explicitRole(parent);
        if (role !== null && roles.has(role)) {
          return true;
        }
      }
    }
    return false;
  }
  function inputRole(input) {
    const type = input.type;
    const hasList = input.hasAttribute("list");
    switch (type) {
      case "button":
      case "image":
      case "reset":
      case "submit":
        return "button";
      case "checkbox":
        return "checkbox";
      case "radio":
        return "radio";
      case "range":
        return "slider";
      case "number":
        return "spinbutton";
      case "search":
        return hasList ? "combobox" : "searchbox";
      case "email":
      case "tel":
      case "text":
      case "url":
        return hasList ? "combobox" : "textbox";
      case "password":
        return "textbox";
      default:
        return "generic";
    }
  }
  function tableCellRole(cell, lookup) {
    const table = cell.closest("table");
    if (!table) {
      return "cell";
    }
    const tableRole = lookup(table);
    if (isPresentational(tableRole)) {
      return "generic";
    }
    return tableRole === "grid" || tableRole === "treegrid" ? "gridcell" : "cell";
  }
  function tableHeaderRole(header, lookup) {
    if (ownerIsPresentational(header.closest("table"), lookup)) {
      return "generic";
    }
    const scope = (header.getAttribute("scope") || "").toLowerCase();
    return scope === "row" || scope === "rowgroup" ? "rowheader" : "columnheader";
  }
  function tablePartRole(part, role, lookup) {
    return ownerIsPresentational(part.closest("table"), lookup) ? "generic" : role;
  }
  function implicitRole(element, lookup = computeRole) {
    switch (element.localName) {
      case "a":
      case "area":
        return element.hasAttribute("href") ? "link" : "generic";
      case "address":
      case "details":
      case "fieldset":
      case "hgroup":
      case "optgroup":
        return "group";
      case "article":
        return "article";
      case "aside":
        if (!hasAncestor(element, SECTIONING_CONTENT)) {
          return "complementary";
        }
        return hasAuthorName(element) ? "complementary" : "generic";
      case "blockquote":
        return "blockquote";
      case "button":
        return "button";
      case "caption":
        return "caption";
      case "code":
        return "code";
      case "datalist":
        return "listbox";
      case "dd":
        return "definition";
      case "del":
        return "deletion";
      case "dfn":
      case "dt":
        return "term";
      case "dialog":
        return "dialog";
      case "em":
        return "emphasis";
      case "figure":
        return "figure";
      case "footer":
        return hasAncestor(element, HEADER_FOOTER_SCOPES, HEADER_FOOTER_SCOPE_ROLES) ? "generic" : "contentinfo";
      case "form":
        return hasAuthorName(element) ? "form" : "generic";
      case "frame":
      case "iframe":
        return "iframe";
      case "h1":
      case "h2":
      case "h3":
      case "h4":
      case "h5":
      case "h6":
        return "heading";
      case "header":
        return hasAncestor(element, HEADER_FOOTER_SCOPES, HEADER_FOOTER_SCOPE_ROLES) ? "generic" : "banner";
      case "hr":
        return "separator";
      case "html":
        return "document";
      case "img":
        if (element.getAttribute("alt") === "" && !hasGlobalAriaAttribute(element) && !canTakeFocus(element)) {
          return "presentation";
        }
        return "img";
      case "input":
        return inputRole(element);
      case "ins":
        return "insertion";
      case "li": {
        const parent = element.parentElement;
        if (!parent || !LIST_PARENTS.has(parent.localName) || ownerIsPresentational(parent, lookup)) {
          return "generic";
        }
        return "listitem";
      }
      case "main":
        return "main";
      case "math":
        return "math";
      case "menu":
      case "ol":
      case "ul":
        return "list";
      case "meter":
        return "meter";
      case "nav":
        return "navigation";
      case "option":
        return "option";
      case "output":
        return "status";
      case "p":
        return "paragraph";
      case "progress":
        return "progressbar";
      case "search":
        return "search";
      case "section":
        return hasAuthorName(element) ? "region" : "generic";
      case "select": {
        const select = element;
        return select.multiple || select.size > 1 ? "listbox" : "combobox";
      }
      case "strong":
        return "strong";
      case "sub":
        return "subscript";
      case "summary":
        return "button";
      case "sup":
        return "superscript";
      case "svg":
        return "graphics-document";
      case "table":
        return "table";
      case "tbody":
      case "tfoot":
      case "thead":
        return tablePartRole(element, "rowgroup", lookup);
      case "td":
        return tableCellRole(element, lookup);
      case "textarea":
        return "textbox";
      case "th":
        return tableHeaderRole(element, lookup);
      case "time":
        return "time";
      case "tr":
        return tablePartRole(element, "row", lookup);
      default:
        return "generic";
    }
  }
  function computeRole(element, lookup = computeRole) {
    if (FRAME_ELEMENTS.has(element.localName)) {
      return "iframe";
    }
    const explicit = explicitRole(element);
    if (explicit === null) {
      return implicitRole(element, lookup);
    }
    if (isPresentational(explicit) && (canTakeFocus(element) || hasGlobalAriaAttribute(element))) {
      return implicitRole(element, lookup);
    }
    return explicit;
  }

  // ../../node_modules/@selenium/atoms/dist/typescript/core/accessibility/context.js
  function createContext(options) {
    return {
      interestingOnly: options === void 0 || options === null || options.interestingOnly !== false,
      roles: /* @__PURE__ */ new Map(),
      hidden: /* @__PURE__ */ new Map(),
      imageMaps: /* @__PURE__ */ new Map(),
      styles: /* @__PURE__ */ new Map(),
      names: /* @__PURE__ */ new Map(),
      descriptions: /* @__PURE__ */ new Map(),
      descendantTexts: /* @__PURE__ */ new Map(),
      contentTexts: /* @__PURE__ */ new Map(),
      referenceTexts: /* @__PURE__ */ new Map(),
      generated: /* @__PURE__ */ new Map(),
      generatedScopes: /* @__PURE__ */ new Map(),
      placed: /* @__PURE__ */ new Set(),
      owned: /* @__PURE__ */ new Map(),
      claimed: /* @__PURE__ */ new Set()
    };
  }
  function roleOf(element, context) {
    let role = context.roles.get(element);
    if (role === void 0) {
      role = computeRole(element, (owner) => roleOf(owner, context));
      context.roles.set(element, role);
    }
    return role;
  }
  function styleOf(element, context, pseudo = "") {
    let perPseudo = context.styles.get(element);
    if (!perPseudo) {
      perPseudo = /* @__PURE__ */ new Map();
      context.styles.set(element, perPseudo);
    }
    let style = perPseudo.get(pseudo);
    if (style === void 0) {
      const view = element.ownerDocument.defaultView;
      style = view ? view.getComputedStyle(element, pseudo || null) : null;
      perPseudo.set(pseudo, style);
    }
    return style;
  }

  // ../../node_modules/@selenium/atoms/dist/typescript/core/accessibility/hidden.js
  var DOCUMENT_NODE = 9;
  var DOCUMENT_FRAGMENT_NODE = 11;
  var NOT_RENDERED = /* @__PURE__ */ Symbol("not rendered");
  function isAriaHidden(element) {
    const value = element.getAttribute("aria-hidden");
    return value !== null && value.trim().toLowerCase() === "true";
  }
  function areaState(area, context) {
    const map = area.closest("map");
    const name = map ? map.getAttribute("name") : null;
    if (!name) {
      return "subtree";
    }
    const known = context.imageMaps.get(name);
    if (known !== void 0) {
      return known;
    }
    let state = "subtree";
    const images = area.ownerDocument.querySelectorAll("img[usemap]");
    for (let i = 0; i < images.length; i++) {
      const image = images[i];
      const usemap = (image.getAttribute("usemap") || "").replace(/^#/, "");
      if (usemap === name && hiddenState(image, context) === "rendered" && !isHiddenByAncestor(image, context)) {
        state = "rendered";
        break;
      }
    }
    context.imageMaps.set(name, state);
    return state;
  }
  function isClosedDetails(element) {
    return element.localName === "details" && !element.hasAttribute("open");
  }
  function isSlot(element) {
    return element.localName === "slot" && "assignedNodes" in element;
  }
  function flatTreeParent(node) {
    const parent = node.parentNode;
    if (!parent) {
      return NOT_RENDERED;
    }
    if (node.assignedSlot) {
      return node.assignedSlot;
    }
    if (parent.nodeType === DOCUMENT_FRAGMENT_NODE) {
      const host = parent.host;
      return host ? host : NOT_RENDERED;
    }
    if (parent.nodeType === DOCUMENT_NODE) {
      return null;
    }
    const parentElement = parent;
    if (parentElement.shadowRoot) {
      return NOT_RENDERED;
    }
    if (isSlot(parentElement) && parentElement.assignedNodes().length > 0) {
      return NOT_RENDERED;
    }
    return parentElement;
  }
  function flatTreeChildren(element) {
    if (isSlot(element)) {
      return element.assignedNodes({ flatten: true });
    }
    if (element.shadowRoot) {
      return element.shadowRoot.childNodes;
    }
    return element.childNodes;
  }
  function isCollapsedDetailsContent(child, parent) {
    if (!isClosedDetails(parent)) {
      return false;
    }
    for (let sibling = parent.firstElementChild; sibling; sibling = sibling.nextElementSibling) {
      if (sibling.localName === "summary") {
        return sibling !== child;
      }
    }
    return true;
  }
  function hiddenState(element, context) {
    let state = context.hidden.get(element);
    if (state === void 0) {
      state = computeHiddenState(element, context);
      context.hidden.set(element, state);
    }
    return state;
  }
  function computeHiddenState(element, context) {
    if (isAriaHidden(element) || element.hasAttribute("inert")) {
      return "subtree";
    }
    if (element.localName === "noscript") {
      return "subtree";
    }
    if (element.localName === "area") {
      return areaState(element, context);
    }
    const style = styleOf(element, context);
    if (!style || style.display === "" || style.display === "none") {
      return "subtree";
    }
    const visibility = style.visibility;
    const invisible = visibility === "hidden" || visibility === "collapse";
    const contentsSkipped = style.getPropertyValue("content-visibility") === "hidden";
    if (invisible && contentsSkipped) {
      return "subtree";
    }
    if (contentsSkipped) {
      return "contents";
    }
    if (invisible) {
      return "self";
    }
    return "rendered";
  }
  function isHiddenByAncestor(element, context) {
    let child = element;
    for (; ; ) {
      const parent = flatTreeParent(child);
      if (parent === NOT_RENDERED) {
        return true;
      }
      if (parent === null) {
        return false;
      }
      const state = hiddenState(parent, context);
      if (isCollapsedDetailsContent(child, parent) || state === "subtree" || state === "contents") {
        return true;
      }
      child = parent;
    }
  }
  function isHidden(element, context) {
    const own = hiddenState(element, context);
    if (own === "self" || own === "subtree") {
      return true;
    }
    return isHiddenByAncestor(element, context);
  }

  // ../../node_modules/@selenium/atoms/dist/typescript/core/accessibility/value.js
  var TEXT_ROLES = /* @__PURE__ */ new Set(["textbox", "searchbox"]);
  var SELECTION_ROLES = /* @__PURE__ */ new Set(["combobox", "listbox"]);
  var RANGE_ROLES = /* @__PURE__ */ new Set(["meter", "progressbar", "scrollbar", "slider", "spinbutton"]);
  function isEmbeddedControl(role) {
    return TEXT_ROLES.has(role) || SELECTION_ROLES.has(role) || RANGE_ROLES.has(role);
  }
  function selectedOptionsText(select) {
    const texts = [];
    for (let i = 0; i < select.options.length; i++) {
      const option = select.options[i];
      if (option.selected) {
        texts.push(option.label || option.text);
      }
    }
    return texts.join(" ");
  }
  function renderedText(element) {
    const text = element.innerText;
    return typeof text === "string" ? text : element.textContent || "";
  }
  function selectedAriaOptions(listbox) {
    const selected2 = listbox.querySelectorAll('[aria-selected="true"]');
    const texts = [];
    for (let i = 0; i < selected2.length; i++) {
      texts.push(renderedText(selected2[i]));
    }
    return texts.join(" ");
  }
  function embeddedValue(element, role) {
    if (RANGE_ROLES.has(role)) {
      const text = element.getAttribute("aria-valuetext");
      if (text !== null && text.trim() !== "") {
        return text.trim();
      }
      const now = element.getAttribute("aria-valuenow");
      if (now !== null) {
        return now.trim();
      }
      return "value" in element ? String(element.value) : null;
    }
    if (TEXT_ROLES.has(role) || SELECTION_ROLES.has(role)) {
      if (element.localName === "select") {
        return selectedOptionsText(element);
      }
      if ("value" in element && typeof element.value === "string") {
        const value = element.value;
        return element.localName === "input" && element.type === "password" ? "•".repeat(value.length) : value;
      }
      if (role === "listbox") {
        return selectedAriaOptions(element);
      }
      return renderedText(element);
    }
    return null;
  }

  // ../../node_modules/@selenium/atoms/dist/typescript/core/accessibility/accname.js
  var TEXT_NODE = 3;
  var ELEMENT_NODE = 1;
  var NAME_FROM_CONTENT = /* @__PURE__ */ new Set([
    "button",
    "cell",
    "checkbox",
    "columnheader",
    "gridcell",
    "heading",
    "link",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "row",
    "rowheader",
    "switch",
    "tab",
    "tooltip",
    "treeitem"
  ]);
  var TEXT_INPUT_TYPES = /* @__PURE__ */ new Set(["email", "number", "password", "search", "tel", "text", "url"]);
  var INLINE_DISPLAYS = /* @__PURE__ */ new Set([
    "inline",
    "inline-block",
    "inline-flex",
    "inline-grid",
    "inline-table",
    "contents",
    "ruby",
    "ruby-base",
    "ruby-text",
    ""
  ]);
  function normalize(text) {
    return text.replace(/\s+/g, " ").trim();
  }
  function attribute(element, name) {
    const value = element.getAttribute(name);
    return value !== null && value.trim() !== "" ? value : null;
  }
  function rootNodeOf(element) {
    return element.getRootNode();
  }
  function referencedElements(element, attributeName) {
    const ids = element.getAttribute(attributeName);
    if (!ids) {
      return [];
    }
    const root = rootNodeOf(element);
    const found = [];
    for (const id of ids.trim().split(/\s+/)) {
      const target = root.getElementById(id);
      if (target) {
        found.push(target);
      }
    }
    return found;
  }
  function fromReferences(element, attributeName, t) {
    const parts = [];
    const listed = /* @__PURE__ */ new Set();
    for (const target of referencedElements(element, attributeName)) {
      if (listed.has(target)) {
        continue;
      }
      listed.add(target);
      let text = t.context.referenceTexts.get(target);
      if (text === void 0) {
        text = textAlternative(target, Object.assign(Object.assign({}, t), { inReference: true, recursive: false, includeHidden: isHidden(target, t.context), skip: null }));
        t.context.referenceTexts.set(target, text);
      }
      parts.push(text);
    }
    return normalize(parts.join(" "));
  }
  var GENERATED_CONTENT_SELECTOR = /::?(before|after)\b/i;
  function sheetDefinesGeneratedContent(sheet) {
    let rules;
    try {
      rules = sheet.cssRules;
    } catch (e) {
      return true;
    }
    return rulesDefineGeneratedContent(rules);
  }
  function rulesDefineGeneratedContent(rules) {
    for (let i = 0; i < rules.length; i++) {
      const rule = rules[i];
      if (typeof rule.selectorText === "string" && GENERATED_CONTENT_SELECTOR.test(rule.selectorText)) {
        return true;
      }
      if (rule.styleSheet && sheetDefinesGeneratedContent(rule.styleSheet)) {
        return true;
      }
      if (rule.cssRules && rulesDefineGeneratedContent(rule.cssRules)) {
        return true;
      }
    }
    return false;
  }
  function scopeDefinesGeneratedContent(scope, t) {
    let defines = t.context.generatedScopes.get(scope);
    if (defines === void 0) {
      defines = false;
      const sheets = scope.styleSheets;
      for (let i = 0; i < sheets.length && !defines; i++) {
        defines = sheetDefinesGeneratedContent(sheets[i]);
      }
      const adopted = scope.adoptedStyleSheets;
      if (adopted) {
        for (let i = 0; i < adopted.length && !defines; i++) {
          defines = sheetDefinesGeneratedContent(adopted[i]);
        }
      }
      t.context.generatedScopes.set(scope, defines);
    }
    return defines;
  }
  function mayHaveGeneratedContent(element, t) {
    if (scopeDefinesGeneratedContent(rootNodeOf(element), t)) {
      return true;
    }
    if (element.shadowRoot && scopeDefinesGeneratedContent(element.shadowRoot, t)) {
      return true;
    }
    const slot = element.assignedSlot;
    if (slot && scopeDefinesGeneratedContent(rootNodeOf(slot), t)) {
      return true;
    }
    if (element.hasAttribute("part")) {
      for (let host = rootNodeOf(element).host; host; host = rootNodeOf(host).host) {
        if (scopeDefinesGeneratedContent(rootNodeOf(host), t)) {
          return true;
        }
      }
    }
    return false;
  }
  function pseudoContent(element, pseudo, t) {
    let texts = t.context.generated.get(element);
    if (texts === void 0) {
      texts = mayHaveGeneratedContent(element, t) ? [readPseudoContent(element, "::before", t), readPseudoContent(element, "::after", t)] : ["", ""];
      t.context.generated.set(element, texts);
    }
    return pseudo === "::before" ? texts[0] : texts[1];
  }
  function endOfString(content, start) {
    const quote = content[start];
    let i = start + 1;
    while (i < content.length && content[i] !== quote) {
      if (content[i] === "\\" && i + 1 < content.length) {
        i++;
      }
      i++;
    }
    return i + 1;
  }
  function endOfFunction(content, start) {
    let depth = 0;
    let i = start;
    while (i < content.length) {
      const char = content[i];
      if (char === '"' || char === "'") {
        i = endOfString(content, i);
        continue;
      }
      if (char === "(") {
        depth++;
      } else if (char === ")" && --depth === 0) {
        return i + 1;
      }
      i++;
    }
    return i;
  }
  function readAttrToken(element, token2) {
    const match = /^attr\(\s*([^\s,)]+)/.exec(token2);
    return match ? element.getAttribute(match[1]) || "" : "";
  }
  function readPseudoContent(element, pseudo, t) {
    const style = styleOf(element, t.context, pseudo);
    if (!style || style.display === "none" || style.visibility === "hidden" || style.visibility === "collapse") {
      return "";
    }
    const content = style.content;
    if (!content || content === "none" || content === "normal") {
      return "";
    }
    let text = "";
    let i = 0;
    while (i < content.length) {
      const char = content[i];
      if (char === '"' || char === "'") {
        const end = endOfString(content, i);
        text += content.slice(i + 1, end - 1).replace(/\\(.)/g, "$1");
        i = end;
      } else if (char === "(") {
        const end = endOfFunction(content, i);
        const start = content.lastIndexOf(" ", i) + 1;
        text += readAttrToken(element, content.slice(start, end));
        i = end;
      } else if (char === "/") {
        text = "";
        i++;
      } else {
        i++;
      }
    }
    return text;
  }
  function isInline(element, t) {
    const style = styleOf(element, t.context);
    return !style || INLINE_DISPLAYS.has(style.display);
  }
  function fromContent(element, t) {
    const cacheable = !t.inReference && !t.includeHidden && t.skip === null && !t.describing;
    if (!cacheable) {
      return computeContentText(element, t);
    }
    let text = t.context.contentTexts.get(element);
    if (text === void 0) {
      text = computeContentText(element, t);
      t.context.contentTexts.set(element, text);
    }
    return text;
  }
  function computeContentText(element, t) {
    const ownTextHidden = !t.includeHidden && hiddenState(element, t.context) === "self";
    let text = ownTextHidden ? "" : pseudoContent(element, "::before", t);
    const textCollapsed = isClosedDetails(element);
    const children = flatTreeChildren(element);
    for (let i = 0; i < children.length; i++) {
      const child = children[i];
      if (child.nodeType === TEXT_NODE) {
        if (!ownTextHidden && !textCollapsed) {
          text += child.nodeValue || "";
        }
        continue;
      }
      if (child.nodeType !== ELEMENT_NODE) {
        continue;
      }
      const childElement = child;
      if (childElement === t.skip || isCollapsedDetailsContent(childElement, childElement.parentElement || element)) {
        continue;
      }
      if (childElement.localName === "br") {
        text += " ";
        continue;
      }
      const childState = t.includeHidden ? "rendered" : hiddenState(childElement, t.context);
      if (childState === "subtree" || childState === "contents") {
        continue;
      }
      const childText = childState === "self" ? fromContent(childElement, Object.assign(Object.assign({}, t), { recursive: true })) : textAlternative(childElement, Object.assign(Object.assign({}, t), { recursive: true }));
      text += isInline(childElement, t) ? childText : ` ${childText} `;
    }
    return text + (ownTextHidden ? "" : pseudoContent(element, "::after", t));
  }
  function firstChildNamed(element, localName) {
    for (let child = element.firstElementChild; child; child = child.nextElementSibling) {
      if (child.localName === localName) {
        return child;
      }
    }
    return null;
  }
  function fromLabels(element, t) {
    const labels = element.labels;
    if (!labels || labels.length === 0) {
      return null;
    }
    const parts = [];
    for (let i = 0; i < labels.length; i++) {
      const label = labels[i];
      parts.push(fromContent(label, Object.assign(Object.assign({}, t), { recursive: true, includeHidden: isHidden(label, t.context), skip: element })));
    }
    const text = normalize(parts.join(" "));
    return text !== "" ? text : null;
  }
  function inputNativeName(input, t) {
    switch (input.type) {
      case "button":
      case "reset":
      case "submit": {
        const label = fromLabels(input, t);
        if (label !== null) {
          return label;
        }
        const value = attribute(input, "value");
        if (value !== null) {
          return value;
        }
        return input.type === "submit" ? "Submit" : input.type === "reset" ? "Reset" : null;
      }
      case "image":
        return attribute(input, "alt") || fromLabels(input, t) || attribute(input, "value");
      default:
        return fromLabels(input, t);
    }
  }
  function nativeName(element, t) {
    switch (element.localName) {
      case "html":
        return (element.ownerDocument.title || "").trim() || null;
      case "input":
        return inputNativeName(element, t);
      case "button":
      case "meter":
      case "output":
      case "progress":
      case "select":
      case "textarea":
        return fromLabels(element, t);
      case "fieldset": {
        const legend = firstChildNamed(element, "legend");
        return legend ? normalize(fromContent(legend, Object.assign(Object.assign({}, t), { recursive: true }))) || null : null;
      }
      case "figure": {
        const caption = firstChildNamed(element, "figcaption");
        return caption ? normalize(fromContent(caption, Object.assign(Object.assign({}, t), { recursive: true }))) || null : null;
      }
      case "table": {
        const caption = firstChildNamed(element, "caption");
        return caption ? normalize(fromContent(caption, Object.assign(Object.assign({}, t), { recursive: true }))) || null : null;
      }
      case "img":
      case "area":
        return attribute(element, "alt");
      case "optgroup":
        return attribute(element, "label");
      case "option":
        return attribute(element, "label");
      case "svg": {
        const title = firstChildNamed(element, "title");
        return title ? normalize(title.textContent || "") || null : null;
      }
      default:
        return null;
    }
  }
  function placeholder(element) {
    if (element.localName === "textarea") {
      return attribute(element, "placeholder");
    }
    if (element.localName === "input" && TEXT_INPUT_TYPES.has(element.type)) {
      return attribute(element, "placeholder");
    }
    return null;
  }
  function isStandardDescendantTraversal(t) {
    return t.recursive && !t.inReference && !t.includeHidden && t.skip === null && !t.describing;
  }
  function textAlternative(node, t) {
    if (node.nodeType === TEXT_NODE) {
      return node.nodeValue || "";
    }
    if (node.nodeType !== ELEMENT_NODE) {
      return "";
    }
    const element = node;
    if (!isStandardDescendantTraversal(t)) {
      return computeTextAlternative(element, t).text;
    }
    let text = t.context.descendantTexts.get(element);
    if (text === void 0) {
      text = computeTextAlternative(element, t).text;
      t.context.descendantTexts.set(element, text);
    }
    return text;
  }
  function computeTextAlternative(element, t) {
    const role = roleOf(element, t.context);
    const embedded = (t.recursive || t.inReference) && isEmbeddedControl(role);
    if (!t.inReference) {
      const referenced = fromReferences(element, t.describing ? "aria-describedby" : "aria-labelledby", t);
      if (referenced !== "") {
        return { text: referenced, source: "reference" };
      }
    }
    if (!t.describing || t.inReference) {
      const label = attribute(element, "aria-label");
      if (label !== null && !embedded) {
        return { text: normalize(label), source: "label" };
      }
    }
    if (embedded) {
      const value = embeddedValue(element, role);
      if (value !== null) {
        return { text: normalize(value), source: "native" };
      }
    }
    if ((element.localName === "img" || element.localName === "area") && element.hasAttribute("alt")) {
      return { text: normalize(element.getAttribute("alt") || ""), source: "native" };
    }
    const native = nativeName(element, t);
    if (native !== null && normalize(native) !== "") {
      return { text: normalize(native), source: "native" };
    }
    if (NAME_FROM_CONTENT.has(role) || t.recursive || t.inReference) {
      const content = normalize(fromContent(element, t));
      if (content !== "") {
        return { text: content, source: "content" };
      }
    }
    const title = attribute(element, "title");
    if (title !== null) {
      return { text: normalize(title), source: "title" };
    }
    const hint = placeholder(element);
    if (hint !== null) {
      return { text: normalize(hint), source: "placeholder" };
    }
    return { text: "", source: "none" };
  }
  function traversal(context, describing) {
    return { context, describing, inReference: false, recursive: false, includeHidden: false, skip: null };
  }
  function computeName(element, context) {
    let result = context.names.get(element);
    if (result === void 0) {
      result = computeTextAlternative(element, traversal(context, false));
      context.names.set(element, result);
    }
    return result;
  }
  function computeDescription(element, context) {
    let description = context.descriptions.get(element);
    if (description === void 0) {
      description = fromReferences(element, "aria-describedby", traversal(context, true));
      if (description === "") {
        const inline = attribute(element, "aria-description");
        if (inline !== null) {
          description = normalize(inline);
        } else {
          const title = attribute(element, "title");
          description = title !== null && computeName(element, context).source !== "title" ? normalize(title) : "";
        }
      }
      context.descriptions.set(element, description);
    }
    return description;
  }

  // ../../node_modules/@selenium/atoms/dist/typescript/core/enabled.js
  var DISABLED_ATTRIBUTE_SUPPORTED = ["BUTTON", "INPUT", "OPTGROUP", "OPTION", "SELECT", "TEXTAREA"];
  function getPreviousElementSibling(node) {
    let sibling = node.previousSibling;
    while (sibling && sibling.nodeType !== 1) {
      sibling = sibling.previousSibling;
    }
    return sibling;
  }
  function isInsideDisabledFieldset(element) {
    let node = element;
    while (node) {
      const parent = node.parentNode;
      if (parent && isElement(parent, "FIELDSET") && getProperty(parent, "disabled")) {
        if (!isElement(node, "LEGEND")) {
          return true;
        }
        let sibling = getPreviousElementSibling(node);
        while (sibling) {
          if (isElement(sibling, "LEGEND")) {
            return true;
          }
          sibling = getPreviousElementSibling(sibling);
        }
      }
      node = parent;
    }
    return false;
  }
  function isEnabled(element) {
    const isSupported = DISABLED_ATTRIBUTE_SUPPORTED.some((tagName) => isElement(element, tagName));
    if (!isSupported) {
      return true;
    }
    if (getProperty(element, "disabled")) {
      return false;
    }
    const parent = element.parentNode;
    if (parent && parent.nodeType === 1 && isElement(element, "OPTGROUP") || isElement(element, "OPTION")) {
      return isEnabled(parent);
    }
    return !isInsideDisabledFieldset(element);
  }

  // ../../node_modules/@selenium/atoms/dist/typescript/core/accessibility/states.js
  var CHECKED_ROLES = /* @__PURE__ */ new Set(["checkbox", "menuitemcheckbox", "menuitemradio", "radio", "switch"]);
  var MIXED_ALLOWED = /* @__PURE__ */ new Set(["checkbox", "menuitemcheckbox"]);
  var ALWAYS_SELECTED_ROLES = /* @__PURE__ */ new Set(["option", "tab", "treeitem"]);
  var SELECTABLE_ROLES = /* @__PURE__ */ new Set(["columnheader", "gridcell", "row", "rowheader"]);
  var LEVEL_ROLES = /* @__PURE__ */ new Set(["comment", "listitem", "row", "tablist", "treeitem"]);
  var VALUE_ROLES = /* @__PURE__ */ new Set([
    "combobox",
    "meter",
    "progressbar",
    "scrollbar",
    "searchbox",
    "slider",
    "spinbutton",
    "textbox"
  ]);
  var DISABLEABLE_ELEMENTS = /* @__PURE__ */ new Set(["button", "input", "optgroup", "option", "select", "textarea"]);
  function token(element, name) {
    const value = element.getAttribute(name);
    return value === null ? null : value.trim().toLowerCase();
  }
  function optionalToken(element, name) {
    const value = token(element, name);
    return value === "" || value === "undefined" ? null : value;
  }
  function tristate(element, name, allowMixed) {
    const value = token(element, name);
    if (value === "true") {
      return true;
    }
    if (value === "mixed" && allowMixed) {
      return "mixed";
    }
    return false;
  }
  function checked(element, role) {
    if (element.localName === "input") {
      const input = element;
      if (input.type === "checkbox" || input.type === "radio") {
        return input.indeterminate && MIXED_ALLOWED.has(role) ? "mixed" : input.checked;
      }
    }
    return tristate(element, "aria-checked", MIXED_ALLOWED.has(role));
  }
  function expanded(element) {
    const value = optionalToken(element, "aria-expanded");
    if (value !== null) {
      return value === "true";
    }
    if (element.localName === "summary") {
      const details = element.parentElement;
      if (details && details.localName === "details") {
        return details.hasAttribute("open");
      }
    }
    return null;
  }
  function selected(element, role) {
    if (element.localName === "option" && role === "option") {
      return element.selected;
    }
    if (ALWAYS_SELECTED_ROLES.has(role)) {
      return token(element, "aria-selected") === "true";
    }
    if (SELECTABLE_ROLES.has(role)) {
      const value = optionalToken(element, "aria-selected");
      return value === null ? null : value === "true";
    }
    return null;
  }
  function ariaLevel(element) {
    const value = element.getAttribute("aria-level");
    if (value === null || !/^\s*\d+\s*$/.test(value)) {
      return null;
    }
    const level2 = parseInt(value, 10);
    return level2 >= 1 ? level2 : null;
  }
  function level(element, role) {
    if (role === "heading") {
      const explicit = ariaLevel(element);
      if (explicit !== null) {
        return explicit;
      }
      const tag2 = /^h([1-6])$/.exec(element.localName);
      return tag2 ? Number(tag2[1]) : 2;
    }
    return LEVEL_ROLES.has(role) ? ariaLevel(element) : null;
  }
  function setsAriaDisabled(element) {
    return token(element, "aria-disabled") === "true";
  }
  function parentOrHost(element) {
    if (element.parentElement) {
      return element.parentElement;
    }
    return element.getRootNode().host || null;
  }
  function isDisabledByAncestor(element) {
    for (let current = parentOrHost(element); current; current = parentOrHost(current)) {
      if (setsAriaDisabled(current)) {
        return true;
      }
    }
    return false;
  }
  function disabled(element, disabledByAncestor) {
    if (setsAriaDisabled(element) || disabledByAncestor && canTakeFocus(element)) {
      return true;
    }
    return DISABLEABLE_ELEMENTS.has(element.localName) && !isEnabled(element);
  }
  function focused(element) {
    const doc = element.ownerDocument;
    if (element === doc.body || element === doc.documentElement) {
      return false;
    }
    const root = element.getRootNode();
    if (root.activeElement !== element) {
      return false;
    }
    return !(element.shadowRoot && element.shadowRoot.activeElement);
  }
  function computeStates(element, role, disabledByAncestor) {
    const states = {};
    if (CHECKED_ROLES.has(role)) {
      states.checked = checked(element, role);
    }
    if (role === "button") {
      const pressed = optionalToken(element, "aria-pressed");
      if (pressed !== null) {
        states.pressed = tristate(element, "aria-pressed", true);
      }
    }
    const isExpanded = expanded(element);
    if (isExpanded !== null) {
      states.expanded = isExpanded;
    }
    const isSelected = selected(element, role);
    if (isSelected !== null) {
      states.selected = isSelected;
    }
    const headingLevel = level(element, role);
    if (headingLevel !== null) {
      states.level = headingLevel;
    }
    if (disabled(element, disabledByAncestor)) {
      states.disabled = true;
    }
    if (focused(element)) {
      states.focused = true;
    }
    return states;
  }
  function computeValue(element, role) {
    return VALUE_ROLES.has(role) ? embeddedValue(element, role) : null;
  }

  // ../../node_modules/@selenium/atoms/dist/typescript/core/accessibility/tree.js
  var ELEMENT_NODE2 = 1;
  var TEXT_NODE2 = 3;
  var CHILDREN_PRESENTATIONAL = /* @__PURE__ */ new Set([
    "button",
    "checkbox",
    "graphics-symbol",
    "img",
    "menuitemcheckbox",
    "menuitemradio",
    "meter",
    "option",
    "progressbar",
    "radio",
    "scrollbar",
    "separator",
    "slider",
    "switch",
    "tab"
  ]);
  var LEAF_ELEMENTS = /* @__PURE__ */ new Set(["audio", "frame", "iframe", "textarea", "video"]);
  function textLeaf(text) {
    return { role: "text", name: text, description: "", states: {}, children: [] };
  }
  function elementNode(element, role, name, context, disabledByAncestor) {
    const node = {
      role,
      name,
      description: computeDescription(element, context),
      states: computeStates(element, role, disabledByAncestor),
      element,
      children: []
    };
    const value = computeValue(element, role);
    if (value !== null) {
      node.value = value;
    }
    const url = linkUrl(element, role);
    if (url !== null) {
      node.url = url;
    }
    return node;
  }
  var HTML_NAMESPACE = "http://www.w3.org/1999/xhtml";
  function linkUrl(element, role) {
    if (role !== "link" || element.namespaceURI !== HTML_NAMESPACE) {
      return null;
    }
    const local = element.localName;
    if (local !== "a" && local !== "area" || !element.hasAttribute("href")) {
      return null;
    }
    return element.href;
  }
  function normalizeText(text) {
    return text.replace(/\s+/g, " ").trim();
  }
  function producesNode(role, name, context) {
    return !context.interestingOnly || !(role === "generic" || isPresentational(role)) || name !== "";
  }
  function isLeaf(element, role) {
    return LEAF_ELEMENTS.has(element.localName) || CHILDREN_PRESENTATIONAL.has(role);
  }
  function visitElement(element, context, above, out) {
    if (context.placed.has(element)) {
      return;
    }
    context.placed.add(element);
    const inherited = above.disabled || !setsAriaDisabled(element) ? above : Object.assign(Object.assign({}, above), { disabled: true });
    const domParent = element.parentElement;
    if (domParent && isCollapsedDetailsContent(element, domParent)) {
      return;
    }
    const hidden = hiddenState(element, context);
    if (hidden === "subtree") {
      return;
    }
    if (hidden === "self") {
      collectChildren(element, context, Object.assign(Object.assign({}, inherited), { textHidden: true }), out);
      return;
    }
    const role = roleOf(element, context);
    const name = computeName(element, context);
    const descend = hidden !== "contents" && !isLeaf(element, role);
    if (!producesNode(role, name.text, context)) {
      if (descend) {
        collectChildren(element, context, Object.assign(Object.assign({}, inherited), { textHidden: false }), out);
      }
      return;
    }
    const node = elementNode(element, role, name.text, context, above.disabled);
    if (descend) {
      collectChildren(element, context, Object.assign(Object.assign({}, inherited), { textHidden: false, textConsumed: inherited.textConsumed || name.source === "content" }), node.children);
    }
    out.push(node);
  }
  function collectChildren(parent, context, inherited, out) {
    const textCollapsed = isClosedDetails(parent);
    const children = flatTreeChildren(parent);
    for (let i = 0; i < children.length; i++) {
      const child = children[i];
      if (child.nodeType === TEXT_NODE2) {
        if (!inherited.textHidden && !inherited.textConsumed && !textCollapsed) {
          const text = normalizeText(child.nodeValue || "");
          if (text !== "") {
            out.push(textLeaf(text));
          }
        }
        continue;
      }
      if (child.nodeType === ELEMENT_NODE2 && !context.claimed.has(child)) {
        visitElement(child, context, inherited, out);
      }
    }
    const owned = context.owned.get(parent);
    if (owned) {
      for (const element of owned) {
        if (isHiddenByAncestor(element, context)) {
          continue;
        }
        visitElement(element, context, Object.assign(Object.assign({}, inherited), { disabled: isDisabledByAncestor(element) }), out);
      }
    }
  }
  function wouldCycle(target, owner, ownerOf) {
    for (let current = owner; current; current = ownerOf.get(current) || current.parentElement) {
      if (target.contains(current)) {
        return true;
      }
    }
    return false;
  }
  function collectOwners(element, out) {
    if (element.hasAttribute("aria-owns")) {
      out.push(element);
    }
    const children = flatTreeChildren(element);
    for (let i = 0; i < children.length; i++) {
      const child = children[i];
      if (child.nodeType === ELEMENT_NODE2) {
        collectOwners(child, out);
      }
    }
  }
  function recordOwnership(root, context) {
    const owners = [];
    collectOwners(root, owners);
    const ownerOf = /* @__PURE__ */ new Map();
    for (const owner of owners) {
      if (isLeaf(owner, roleOf(owner, context))) {
        continue;
      }
      const scope = owner.getRootNode();
      const targets = [];
      for (const id of (owner.getAttribute("aria-owns") || "").trim().split(/\s+/)) {
        const target = id ? scope.getElementById(id) : null;
        if (target && !context.claimed.has(target) && !wouldCycle(target, owner, ownerOf)) {
          targets.push(target);
          context.claimed.add(target);
          ownerOf.set(target, owner);
        }
      }
      if (targets.length) {
        context.owned.set(owner, targets);
      }
    }
  }
  function buildTree(root, context) {
    recordOwnership(root, context);
    context.placed.add(root);
    const role = roleOf(root, context);
    const name = computeName(root, context);
    const disabledByAncestor = isDisabledByAncestor(root);
    const node = elementNode(root, role, name.text, context, disabledByAncestor);
    const hidden = hiddenState(root, context);
    const descend = hidden !== "subtree" && hidden !== "contents" && !isLeaf(root, role) && !isHiddenByAncestor(root, context);
    if (descend) {
      collectChildren(root, context, {
        textHidden: hidden === "self",
        textConsumed: name.source === "content",
        disabled: disabledByAncestor || setsAriaDisabled(root)
      }, node.children);
    }
    return node;
  }

  // ../../node_modules/@selenium/atoms/dist/typescript/core/accessibility/snapshot.js
  var DOCUMENT_NODE2 = 9;
  function isDocument(node) {
    return !!node && typeof node === "object" && node.nodeType === DOCUMENT_NODE2;
  }
  function resolveRoot(root) {
    if (root === void 0 || root === null) {
      return document.documentElement;
    }
    if (isDocument(root)) {
      return root.documentElement;
    }
    if (!isElement(root)) {
      throw new Error("accessibilitySnapshot: root must be an Element or a Document");
    }
    if (!root.isConnected) {
      throw new Error("accessibilitySnapshot: root is detached from its document");
    }
    return root;
  }
  function accessibilitySnapshot(root, options) {
    return buildTree(resolveRoot(root), createContext(options));
  }
  var snapshot_default = accessibilitySnapshot;

  // src/dates.ts
  var LEFT = "";
  var RIGHT = "";
  var UP = "";
  var DOWN = "";
  var BACKSPACE = "";
  var TAKES = {
    date: "2026-12-31",
    "datetime-local": "2026-12-31T14:30",
    month: "2026-12",
    week: "2026-W53",
    time: "14:30"
  };
  var TYPED = ["year", "month", "week", "day", "dayPeriod", "hour", "minute", "second", "fractionalSecond"];
  var DAY = { year: "numeric", month: "2-digit", day: "2-digit" };
  function partsOf(type, locale, seconds, millis) {
    const time = {
      hour: "numeric",
      minute: "2-digit",
      ...seconds || millis ? { second: "2-digit" } : {},
      ...millis ? { fractionalSecondDigits: 3 } : {}
    };
    const options = type === "time" ? time : type === "date" ? DAY : type === "datetime-local" ? { ...DAY, ...time } : { year: "numeric", month: "long" };
    const format = new Intl.DateTimeFormat(locale, { ...options, calendar: "gregory", numberingSystem: "latn" });
    return format.formatToParts(0).map((p) => type === "week" && p.type === "month" ? "week" : p.type).filter((p) => TYPED.includes(p));
  }
  function digitsOf(value, firefox, halves) {
    const [, year = "", week = "", month = "", day = "", hour = "", minute = "", second = "00", millis = ""] = /^(?:(\d{4,})-(?:W(\d\d)|(\d\d))(?:-(\d\d))?)?T?(?:(\d\d):(\d\d)(?::(\d\d)(?:\.(\d+))?)?)?$/.exec(value) ?? [];
    const digits = { year, week, month, day, minute, second, fractionalSecond: millis.padEnd(3, "0") };
    if (!halves || firefox) return { ...digits, hour, dayPeriod: "" };
    return { ...digits, hour: String((Number(hour) + 11) % 12 + 1).padStart(2, "0"), dayPeriod: Number(hour) < 12 ? UP : DOWN };
  }
  function keysFor(parts, value, firefox) {
    const first = parts.slice(1).map(() => LEFT);
    const keys = [...first, ...parts.flatMap(() => [BACKSPACE, RIGHT])];
    if (value === "") return keys;
    const digits = digitsOf(value, firefox, parts.includes("dayPeriod"));
    for (const part of TYPED) {
      const at = parts.indexOf(part);
      if (at < 0 || !digits[part]) continue;
      keys.push(...first, ...parts.slice(0, at).map(() => RIGHT), ...digits[part]);
    }
    return keys;
  }
  var finer = (time, ms) => Math.abs(time % ms) > 0;
  function shown(input, ms) {
    const step = input.step === "" ? 60 : Number(input.step);
    const from = [input.min, input.defaultValue].map((text) => valueOf(input, text)?.valueAsNumber ?? NaN);
    return step > 0 && finer(Math.round(step * 1e3), ms) || [input.valueAsNumber, ...from].some((time) => finer(time, ms));
  }
  var special = (el) => el?.localName === "input" && (el.type === "color" || el.type in TAKES);
  function valueOf(input, text) {
    const value = input.ownerDocument.createElement("input");
    value.type = input.type;
    value.value = text;
    return value.value === "" && text !== "" ? null : value;
  }
  var Filler = class {
    #begun;
    #win;
    #shut;
    /** `shut` shuts the picker of an input if it is open: it would take the keys. */
    constructor(win, shut) {
      this.#win = win;
      this.#shut = shut;
      win.addEventListener("input", (e) => {
        const begun = this.#begun;
        if (e.isTrusted && begun && e.composedPath()[0] === begun.input) begun.has = begun.input.valueAsNumber;
      }, true);
    }
    /** `aimed` is what was pressed, and `active` what has the focus and gets the keys. */
    begin(aimed, active, text, locale) {
      this.#begun = void 0;
      if (!special(active)) return special(aimed) ? {} : null;
      const input = active;
      const takes = TAKES[input.type];
      if (!takes) return {};
      const least = shown(input, 1e3) ? 1 : shown(input, 6e4) ? 1e3 : 6e4;
      const value = valueOf(input, text);
      const want = value?.valueAsNumber ?? NaN;
      if (!value || input.type.includes("time") && finer(want, least)) {
        return { takes: least < 6e4 ? `${takes}:15` : takes };
      }
      this.#shut(input);
      const parts = partsOf(input.type, locale || this.#win.navigator.language, least < 6e4, least === 1);
      this.#begun = { input, want, has: input.valueAsNumber };
      return { keys: keysFor(parts, value.value, "mozInnerScreenX" in this.#win) };
    }
    end() {
      const begun = this.#begun;
      this.#begun = void 0;
      return begun !== void 0 && Object.is(begun.has, begun.want);
    }
  };

  // src/said.ts
  var INLINE = /^(inline|contents|ruby)/;
  var NOT_TEXT = /* @__PURE__ */ new Set([
    "script",
    "style",
    "template",
    "noscript",
    "title",
    "desc",
    "metadata",
    "defs",
    "select",
    "textarea",
    "progress",
    "meter",
    "video",
    "audio",
    "canvas",
    "iframe"
  ]);
  var isElement2 = (n) => n.nodeType === 1;
  function said(n) {
    if (n.nodeType === 9) return said(n.body ?? n.documentElement);
    if (!isElement2(n)) return n.nodeValue ?? "";
    for (let el = n; el; el = el.assignedSlot ?? el.parentNode ?? el.host ?? null) {
      if (isElement2(el) && getComputedStyle(el).opacity === "0") return "";
    }
    return NOT_TEXT.has(n.localName) ? "" : inside(n);
  }
  function named(el) {
    if (getComputedStyle(el).display === "none" || el.getAttribute("aria-hidden") === "true") return "";
    return el.getAttribute("aria-label") ?? (el.localName === "img" ? el.getAttribute("alt") ?? "" : inside(el, named, (text) => text));
  }
  function inside(el, say = inside, written = inCase) {
    const st = getComputedStyle(el);
    if (st.contentVisibility === "hidden") return "";
    let text = "";
    for (const child of childrenOf(el)) {
      if (!isElement2(child)) {
        if (child.nodeType === 3 && st.visibility === "visible") text += written(child.nodeValue ?? "", st.textTransform);
        continue;
      }
      const { display, opacity } = getComputedStyle(child);
      if (display === "none" || opacity === "0" || NOT_TEXT.has(child.localName)) continue;
      if (child.localName === "br") text += "\n";
      else text += INLINE.test(display) ? say(child) : `
${say(child)}
`;
    }
    return text;
  }
  function childrenOf(el) {
    if (el.shadowRoot) return [...el.shadowRoot.childNodes];
    if (el.localName === "details" && !el.open) {
      return [...el.children].filter((c) => c.localName === "summary").slice(0, 1);
    }
    const assigned = el.localName === "slot" ? el.assignedNodes() : [];
    return assigned.length ? assigned : [...el.childNodes];
  }
  function inCase(text, transform) {
    if (transform === "uppercase") return text.toUpperCase();
    if (transform === "lowercase") return text.toLowerCase();
    return transform === "capitalize" ? text.replace(/(?<![\p{L}\p{N}\p{M}_'’])\p{L}/gu, (c) => c.toUpperCase()) : text;
  }
  var CONTROLS = "a, button, input, select, textarea, [role=button], [role=link]";
  function isControls(dd) {
    if (!dd.querySelector(CONTROLS)) return false;
    const texts = dd.ownerDocument.createTreeWalker(dd, NodeFilter.SHOW_TEXT);
    while (texts.nextNode()) {
      const text = texts.currentNode;
      const parent = text.parentElement;
      if (text.data.trim() && parent && !parent.closest(CONTROLS) && parent.getClientRects().length > 0) return false;
    }
    return true;
  }
  function termsOf(dd) {
    const terms = [];
    let isFirst = true;
    for (let el = dd.previousElementSibling; el; el = el.previousElementSibling) {
      if (el.localName === "dt") terms.unshift(named(el));
      else if (el.localName === "dd") {
        if (terms.length > 0) break;
        isFirst = false;
      } else if (!/^(script|template)$/.test(el.localName)) break;
    }
    let next = dd.nextElementSibling;
    while (next && /^(script|template)$/.test(next.localName)) next = next.nextElementSibling;
    if (!isFirst && next?.localName !== "dd" && isControls(dd)) return "";
    return terms.join(" ");
  }

  // src/tree.ts
  var TEXTLIKE_INPUTS = /* @__PURE__ */ new Set(["date", "datetime-local", "month", "week", "time", "color"]);
  function departure(el, role, kind, hidden, browser, name) {
    const t = tag(el);
    if (browser === "firefox") {
      const why = firefoxDeparture(el, role, kind, name);
      if (why) return why;
    }
    if (kind === "role") {
      if (role === "textbox" && isEditableRoot(el)) {
        return "Spul reports an editable region as a textbox; the browser calls it generic";
      }
      if (role === "textbox" && t === "input" && TEXTLIKE_INPUTS.has(el.type)) {
        return "Spul reports date, time and colour inputs as textboxes; the browser has its own roles";
      }
      if (role === "button" && t === "summary") {
        return "the browser gives a summary its own disclosure role";
      }
      if (role === "iframe" && t === "iframe") {
        return "the browser's accessibility locator does not match iframes";
      }
      if (browser === "chrome" && TABLE_ROLES.has(role) && isLayoutTable(el.closest("table"))) {
        return "the browser treats a table without headers or a caption as a layout table";
      }
      const modal = el.ownerDocument.querySelector(":modal");
      if (hidden && modal && !contains(modal, el)) {
        return "the browser leaves content behind a modal dialog out of its tree; Spul marks it hidden";
      }
      return null;
    }
    if (role === "button" && isFileInput(el)) return "the browser names a file input itself";
    if (role === "row") return "the browser does not name rows from their content";
    if (role === "definition" && t === "dd") return "Spul names a definition by its term; the browser gives it no name";
    if (role === "term" && t === "dt" && name === "") return "ARIA gives a term no name from its content; the browser does";
    if (role === "figure" && el.querySelector(":scope > figcaption")) {
      return "the browser does not find a figure by its figcaption";
    }
    if ((el.getAttribute("aria-label") ?? el.textContent ?? "").includes(" ")) {
      return "the atoms turn a non-breaking space into a space; the browser keeps it";
    }
    const label = el.getAttribute("aria-label");
    if (label !== null && label !== label.trim()) {
      return "the browser's locator does not match an aria-label with leading or trailing spaces";
    }
    return null;
  }
  function firefoxDeparture(el, role, kind, name) {
    const t = tag(el);
    if (kind === "role") {
      if (role === "rowgroup" && ["tbody", "thead", "tfoot"].includes(t) && !el.hasAttribute("role")) {
        return "Firefox does not expose a table's row groups";
      }
      const select = el.closest("select");
      if (role === "option" && select && !select.multiple && select.size <= 1) {
        return "Firefox's locator does not reach the options of a closed select";
      }
      if (role === "textbox" && t === "input" && el.type === "password") {
        return "Firefox's locator does not report a password input as a textbox";
      }
      const img = el;
      if (role === "img" && t === "img" && img.complete && img.naturalWidth === 0 && img.alt !== "") {
        return "Firefox does not expose an image that failed to load as an image";
      }
      return null;
    }
    if (role === "button" && t === "input" && el.type === "submit" && !el.hasAttribute("value")) {
      return 'Firefox names a submit input without a value "Submit Query"';
    }
    if (t === "li" && el.hasAttribute("role") && !el.hasAttribute("aria-label") && !el.hasAttribute("aria-labelledby") && getComputedStyle(el).display === "list-item" && getComputedStyle(el).listStyleType !== "none" && name === collapse(el.textContent ?? "")) {
      return "Firefox puts a list item's marker in its name when the item has another role";
    }
    return null;
  }
  function firefoxOnly(el) {
    if (tag(el) === "figcaption") {
      return "Firefox gives a figcaption the caption role; ARIA gives it none";
    }
    return null;
  }
  var TABLE_ROLES = /* @__PURE__ */ new Set(["table", "rowgroup", "row", "cell", "columnheader", "rowheader"]);
  function isLayoutTable(table) {
    if (!table || table.hasAttribute("role")) return false;
    return !table.querySelector("th, caption, thead, [role], [aria-label]") && !table.hasAttribute("aria-label") && !table.hasAttribute("summary");
  }
  function browserOnly(el, browser) {
    const root = el.getRootNode();
    if (root instanceof ShadowRoot && root.host.shadowRoot !== root) {
      const host = root.host;
      if (tag(host) === "input" && TEXTLIKE_INPUTS.has(host.type)) {
        return "the browser lists the parts of a date, time or colour input's own controls";
      }
      return "Spul cannot see into closed shadow roots";
    }
    if (tag(el) === "form" && !["aria-label", "aria-labelledby", "title"].some((a) => el.hasAttribute(a))) {
      return "ARIA gives a form without a name no role; the browser still calls it form";
    }
    for (let n = el; n; n = flatParent(n)) {
      if (!isElement3(n)) continue;
      if (browser === "chrome" && n.getAttribute("aria-hidden") === "true") {
        return "the browser's accessibility locator still matches aria-hidden content";
      }
      if (n === el) continue;
      const role = n.getAttribute("role")?.trim().split(/\s+/)[0];
      if (role ? PRESENTATIONAL_CHILDREN.has(role) : tag(n) === "button") {
        return "ARIA makes a button's or image's children presentational; the browser still lists them";
      }
    }
    return null;
  }
  var PRESENTATIONAL_CHILDREN = /* @__PURE__ */ new Set([
    "button",
    "checkbox",
    "img",
    "image",
    "meter",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "progressbar",
    "radio",
    "scrollbar",
    "separator",
    "slider",
    "switch",
    "tab"
  ]);
  var STATE_ORDER = [
    "hidden",
    "disabled",
    "focusable",
    "focused",
    "checked",
    "mixed",
    "selected",
    "current",
    "expanded",
    "modal",
    "readonly",
    "required",
    "invalid"
  ];
  var PRESS = /* @__PURE__ */ new Set([
    "button",
    "link",
    "checkbox",
    "radio",
    "switch",
    "option",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "tab",
    "treeitem"
  ]);
  var TYPE = /* @__PURE__ */ new Set(["textbox", "searchbox", "spinbutton"]);
  function collapse(s) {
    return s.replace(/\s+/g, " ").trim();
  }
  function isElement3(n) {
    return n.nodeType === 1;
  }
  function isText(n) {
    return n.nodeType === 3;
  }
  function tag(el) {
    return el.localName;
  }
  function flatChildren(n) {
    if (isElement3(n) && n.shadowRoot) return [...n.shadowRoot.childNodes];
    if (isElement3(n) && tag(n) === "details" && !n.open) {
      const summary = [...n.children].find((c) => tag(c) === "summary");
      return summary ? [summary] : [];
    }
    if (isElement3(n) && tag(n) === "slot") {
      const assigned = n.assignedNodes();
      return assigned.length ? assigned : [...n.childNodes];
    }
    return [...n.childNodes];
  }
  function mayBeDrawnByPage(el) {
    return tag(el) === "input" && /^(checkbox|radio)$/.test(el.type);
  }
  var DRAWN_SCALE = 2;
  var CLEAR = /^transparent$|^rgba\(.*, 0\)$|\/ 0\)$/;
  function drawsAnything(st) {
    if (!CLEAR.test(st.backgroundColor) || st.backgroundImage !== "none" || st.boxShadow !== "none") return true;
    return ["Top", "Right", "Bottom", "Left"].some(
      (side) => parseFloat(st[`border${side}Width`]) > 0 && !CLEAR.test(st[`border${side}Color`])
    );
  }
  var TAKES_CLICKS = "[*|href],button,input,select,textarea,details,iframe,embed,object,audio[controls],video[controls],img[usemap],[tabindex],summary,[contenteditable],[role]:not([role=img],[role=presentation],[role=none])";
  function isCutAway(el, r) {
    if (r.width < 2 || r.height < 2) return true;
    const { clip, clipPath } = getComputedStyle(el);
    const [top, right, bottom, left] = (clip.match(/-?[\d.]+/g) ?? []).map(Number);
    if (left !== void 0 && (bottom - top < 2 || right - left < 2)) return true;
    return /^(inset\((50|100)%|circle\(0)/.test(clipPath);
  }
  function draws(el) {
    if (paintOf(el) !== "nothing" || drawsAnything(getComputedStyle(el))) return true;
    return ["::before", "::after"].some((pseudo) => {
      const st = getComputedStyle(el, pseudo);
      if (st.content === "none" || st.content === "normal" || st.opacity === "0") return false;
      return st.content !== '""' || drawsAnything(st);
    });
  }
  function clickReaches(el, box) {
    for (let n = el; n; n = flatParent(n)) {
      if (n === box) return true;
      if (!isElement3(n)) continue;
      if (tag(n) === "label") return n.control === box;
      if (n.matches(TAKES_CLICKS)) return false;
    }
    return false;
  }
  function flatParent(n) {
    const slot = n.assignedSlot;
    if (slot) return slot;
    const p = n.parentNode;
    if (p && p.nodeType === 11) return p.host;
    return p;
  }
  function contains(outer, inner) {
    for (let n = inner; n; n = flatParent(n)) if (n === outer) return true;
    return false;
  }
  function isEditableRoot(el) {
    const h = el;
    return h.isContentEditable === true && !(h.parentElement?.isContentEditable ?? false);
  }
  var PLAIN = /* @__PURE__ */ new Set(["generic", "none", "presentation"]);
  function unrendered(el) {
    if (["head", "script", "style", "template", "noscript", "title"].includes(tag(el))) return true;
    if (el.getAttribute("aria-hidden") === "true" || el.hasAttribute("inert")) return true;
    const style = getComputedStyle(el);
    return style.display === "none" || style.contentVisibility === "hidden";
  }
  function isFileInput(el) {
    return tag(el) === "input" && el.type === "file";
  }
  function isFrame(el) {
    return tag(el) === "iframe" || tag(el) === "frame";
  }
  function placeOf(el) {
    const box = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    const scale2 = Math.abs(box.width - el.offsetWidth) < 1 ? 1 : box.width / el.offsetWidth || 1;
    return {
      left: box.left + (el.clientLeft + parseFloat(style.paddingLeft)) * scale2,
      top: box.top + (el.clientTop + parseFloat(style.paddingTop)) * scale2,
      scale: scale2
    };
  }
  function deepActive(doc) {
    let a = doc.activeElement;
    while (a?.shadowRoot?.activeElement) a = a.shadowRoot.activeElement;
    return a;
  }
  function statesOf(el, role, aria, hidden, focused2) {
    const s = /* @__PURE__ */ new Set();
    if (hidden) s.add("hidden");
    const disabled2 = aria["disabled"] === true || el.matches(":disabled");
    if (disabled2) s.add("disabled");
    const h = el;
    if (!disabled2 && (h.tabIndex >= 0 || el.hasAttribute("tabindex") || isEditableRoot(el))) s.add("focusable");
    if (el === focused2 || aria["focused"] === true) s.add("focused");
    const checked2 = role === "option" || role === "treeitem" ? el.getAttribute("aria-checked") : String(aria["checked"]);
    if (checked2 === "true") s.add("checked");
    if (checked2 === "mixed") s.add("mixed");
    if (aria["selected"] === true) s.add("selected");
    if (aria["expanded"] === true) s.add("expanded");
    if (!["", "false"].includes(el.getAttribute("aria-current") ?? "")) s.add("current");
    const ariaTrue = (attr) => el.getAttribute(attr) === "true";
    if ((role === "dialog" || role === "alertdialog") && (el.matches(":modal") || ariaTrue("aria-modal"))) {
      s.add("modal");
    }
    const t = tag(el);
    if ((t === "input" || t === "textarea") && el.readOnly || ariaTrue("aria-readonly")) {
      s.add("readonly");
    }
    if (el.required === true || ariaTrue("aria-required")) s.add("required");
    if (ariaTrue("aria-invalid") || matchesSafe(el, ":user-invalid")) s.add("invalid");
    return STATE_ORDER.filter((x) => s.has(x));
  }
  function matchesSafe(el, selector) {
    try {
      return el.matches(selector);
    } catch {
      return false;
    }
  }
  function actionsOf(el, role) {
    if (role === "combobox") return tag(el) === "select" ? ["press"] : ["type"];
    if (PRESS.has(role)) return ["press"];
    if (TYPE.has(role)) return ["type"];
    return [];
  }
  function viewportSize(doc) {
    const win = doc.defaultView;
    const root = doc.scrollingElement ?? (doc.compatMode === "CSS1Compat" ? doc.documentElement : null);
    return { width: root?.clientWidth || win.innerWidth, height: root?.clientHeight || win.innerHeight };
  }
  var AXES = [
    { overflow: "overflowX", start: "left", end: "right", size: "width", at: "scrollLeft", all: "scrollWidth", shown: "clientWidth", box: "offsetWidth" },
    { overflow: "overflowY", start: "top", end: "bottom", size: "height", at: "scrollTop", all: "scrollHeight", shown: "clientHeight", box: "offsetHeight" }
  ];
  function holdsFixed(style) {
    const isSet = (value) => !!value && value !== "none";
    return [style.transform, style.translate, style.scale, style.rotate, style.perspective, style.filter].some(isSet) || isSet(style.getPropertyValue("backdrop-filter")) || /transform|translate|scale|rotate|perspective|filter/.test(style.willChange) || /paint|layout|strict|content/.test(style.contain);
  }
  function* cutters(doc, n, withBody = false) {
    let out = isElement3(n) ? getComputedStyle(n).position : "";
    for (let p = flatParent(n); p && isElement3(p); p = flatParent(p)) {
      if (p === doc.scrollingElement) continue;
      const style = getComputedStyle(p);
      const isOut = out === "fixed" || out === "absolute";
      const moves = !isOut || holdsFixed(style) || out === "absolute" && style.position !== "static";
      if (moves) out = style.position;
      if (p === doc.body && !(withBody && isOwnScroller(doc, p, style))) continue;
      if (style.overflowX !== "visible" || style.overflowY !== "visible") yield { el: p, style, moves };
    }
  }
  function isOwnScroller(doc, body, style) {
    const root = getComputedStyle(doc.documentElement);
    if (root.overflowX === "visible" && root.overflowY === "visible") return false;
    return AXES.some((axis) => reach(body, style, axis).some((far) => far !== 0));
  }
  function insideOf(panel, style) {
    const box = panel.getBoundingClientRect();
    if (style.display === "inline") return box;
    const [x, y] = [scale(panel, box, AXES[0]), scale(panel, box, AXES[1])];
    return new DOMRect(
      box.x + panel.clientLeft * x,
      box.y + panel.clientTop * y,
      panel.clientWidth * x,
      panel.clientHeight * y
    );
  }
  function uncut(doc, n, area) {
    const left = { ...area };
    for (const { el: p, style } of cutters(doc, n)) {
      const box = insideOf(p, style);
      for (const { overflow, start, end } of AXES) {
        if (style[overflow] === "visible") continue;
        left[start] = Math.max(left[start], box[start]);
        left[end] = Math.min(left[end], box[end]);
      }
    }
    return left;
  }
  function isReversed(style, axis) {
    const upright = !/^(vertical|sideways)/.test(style.writingMode);
    const flows = /flex/.test(style.display) ? style.flexDirection : "";
    return axis.start === "left" === upright ? style.direction === "rtl" !== (flows === "row-reverse") : /-rl$/.test(style.writingMode) !== (flows === "column-reverse");
  }
  function reach(panel, style, axis) {
    const shown2 = panel[axis.shown];
    if (!/^(auto|scroll)$/.test(style[axis.overflow]) || shown2 <= 1) return [0, 0];
    return range(panel, style, axis);
  }
  function range(panel, style, axis) {
    const most = panel[axis.all] - panel[axis.shown];
    const at = panel[axis.at];
    return at < 0 || isReversed(style, axis) ? [-most - at, -at] : [-at, most - at];
  }
  function scale(panel, box, axis) {
    return box[axis.size] / panel[axis.box] || 1;
  }
  function keptBy(doc, n, r, isOpen2) {
    const box = { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
    let isMoved = false;
    for (const { el: p, style, moves } of cutters(doc, n)) {
      const c = insideOf(p, style);
      for (const axis of AXES) {
        const { overflow, start, end } = axis;
        if (style[overflow] === "visible") continue;
        if (Math.min(box[end], c[end]) - Math.max(box[start], c[start]) >= 1) continue;
        const [back, on] = moves ? reach(p, style, axis) : [0, 0];
        const by = scale(p, p.getBoundingClientRect(), axis);
        const from = Math.max(c[start], box[start] - on * by);
        const to = Math.min(c[end], box[end] - back * by);
        if ((back !== 0 || on !== 0) && to - from >= 1 && isOpen2(p)) {
          isMoved = true;
          box[start] = from;
          box[end] = to;
        } else if (box[start] >= c[end] || box[end] <= c[start]) {
          return void 0;
        }
      }
    }
    return isMoved ? box : r;
  }
  function seenOf(doc, panel, inside2) {
    const { width, height } = viewportSize(doc);
    return uncut(doc, panel, {
      left: Math.max(0, inside2.left),
      top: Math.max(0, inside2.top),
      right: Math.min(width, inside2.right),
      bottom: Math.min(height, inside2.bottom)
    });
  }
  var isEmpty = (e) => e.right - e.left < 1 || e.bottom - e.top < 1;
  function* pointsOver(doc, panel, seen) {
    for (const [fx, fy] of [...SAMPLES, [0.5, 1], [0.5, 0], [1, 0.5], [0, 0.5]]) {
      const inset = (from, to, f) => to - from < 4 ? (from + to) / 2 : Math.floor(from + 1 + (to - from - 3) * f);
      const x = inset(seen.left, seen.right, fx);
      const y = inset(seen.top, seen.bottom, fy);
      const hit = deepElementFromPoint(doc, x, y);
      if (hit && contains(panel, hit)) yield { x, y, hit };
    }
  }
  function isTurnable(doc, panel, modals) {
    if (modals.length > 0 && !modals.some((modal) => contains(modal, panel))) return false;
    const seen = seenOf(doc, panel, insideOf(panel, getComputedStyle(panel)));
    return isEmpty(seen) || !pointsOver(doc, panel, seen).next().done;
  }
  function wheelTowards(doc, n, r) {
    const middle = (e, axis) => (e[axis.start] + e[axis.end]) / 2;
    const { width, height } = viewportSize(doc);
    const [mx, my] = [middle(r, AXES[0]), middle(r, AXES[1])];
    const inSight = mx >= 0 && my >= 0 && mx < width && my < height && deepElementFromPoint(doc, mx, my);
    if (inSight && contains(isElement3(n) ? n : flatParent(n), inSight)) return null;
    let target = r;
    let lacks = [];
    let atLeast = null;
    for (const { el: p, style, moves } of cutters(doc, n, true)) {
      if (!moves) continue;
      const box = p.getBoundingClientRect();
      const c = insideOf(p, style);
      const seen = seenOf(doc, p, c);
      const by2 = { left: 0, top: 0 };
      const short = [];
      for (const axis of AXES) {
        const { start, end, size } = axis;
        const at = middle(target, axis);
        if (lacks.length > 0 ? !lacks.includes(axis) : at >= c[start] && at < c[end]) continue;
        const [back, on] = reach(p, style, axis);
        const needed = Math.max(1, target[end] - target[start]);
        const fits = seen[end] - seen[start] >= (needed < c[size] ? needed : c[size] / 2);
        const far = (at - middle(fits ? seen : c, axis)) / scale(p, box, axis);
        by2[start] = Math.min(on, Math.max(back, far));
        if (Math.abs(by2[start]) < 1) by2[start] = 0;
        else if (!fits) short.push(axis);
      }
      if (by2.left === 0 && by2.top === 0) continue;
      for (const axis of AXES) if (seen[axis.end] - seen[axis.start] < 1 && !short.includes(axis)) short.push(axis);
      const turn2 = isEmpty(seen) ? null : turnOver(doc, p, seen, by2, atLeast === null);
      if (short.length === 0) return turn2 ?? atLeast;
      atLeast ??= turn2;
      target = c;
      lacks = short;
    }
    const page = doc.scrollingElement;
    if (lacks.length === 0 || !page) return atLeast;
    const styles = [page, doc.body].map((e) => getComputedStyle(e));
    const by = { left: 0, top: 0 };
    for (const axis of lacks) {
      if (styles.some((style) => /^(hidden|clip)$/.test(style[axis.overflow]))) continue;
      const [back, on] = range(page, styles[0], axis);
      by[axis.start] = Math.min(on, Math.max(back, middle(target, axis) - (axis.start === "left" ? width : height) / 2));
    }
    if (Math.abs(by.left) < 1 && Math.abs(by.top) < 1) return atLeast;
    const turn = turnOver(doc, page, { left: 0, top: 0, right: width, bottom: height }, by, false);
    return turn ?? atLeast ?? { x: Math.floor(width / 2), y: Math.floor(height / 2), dx: by.left, dy: by.top };
  }
  function turnOver(doc, panel, seen, by, orInside) {
    let any = null;
    for (const { x, y, hit } of pointsOver(doc, panel, seen)) {
      const turn = { x, y, dx: by.left, dy: by.top };
      if (!isTakenInside(doc, panel, hit, by)) return turn;
      if (orInside) any ??= turn;
    }
    return any;
  }
  function isTakenInside(doc, panel, hit, by) {
    for (let n = hit; n && n !== panel; n = flatParent(n)) {
      if (!isElement3(n) || n === doc.body) continue;
      const el = n;
      const style = getComputedStyle(el);
      if (AXES.some((axis) => by[axis.start] !== 0 && reach(el, style, axis).some((far) => far !== 0))) return true;
    }
    return false;
  }
  var SAMPLES = [
    [0.5, 0.5],
    [0.25, 0.25],
    [0.75, 0.25],
    [0.25, 0.75],
    [0.75, 0.75]
  ];
  function union(boxes) {
    const left = Math.min(...boxes.map((b) => b.left));
    const top = Math.min(...boxes.map((b) => b.top));
    const right = Math.max(...boxes.map((b) => b.right));
    const bottom = Math.max(...boxes.map((b) => b.bottom));
    return new DOMRect(left, top, right - left, bottom - top);
  }
  function boundsOf(r) {
    return { x: r.x, y: r.y, width: r.width, height: r.height };
  }
  function textAfter(from, to) {
    let said2 = "";
    for (let n = from.nextSibling; n; n = n.nextSibling) {
      if (isText(n)) {
        if (n.assignedSlot !== from.assignedSlot) return;
        said2 += n.data;
      } else if (n.nodeType !== 8) return;
      if (n === to) break;
    }
    const newline = /\n\s*$/.test(from.data) || /^\s*\n/.test(said2);
    const keepsLines = newline && /^(pre|break)/.test(getComputedStyle(flatParent(from)).whiteSpace);
    return keepsLines ? void 0 : said2;
  }
  function deepElementFromPoint(doc, x, y) {
    let e = doc.elementFromPoint(x, y);
    while (e?.shadowRoot) {
      const inner = e.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === e) break;
      e = inner;
    }
    return e;
  }
  var DRAWN = /* @__PURE__ */ new Set([
    "img",
    "video",
    "canvas",
    "iframe",
    "embed",
    "object",
    "input",
    "textarea",
    "select",
    "progress",
    "meter"
  ]);
  function paintOf(el) {
    const t = tag(el);
    if (DRAWN.has(t) || el instanceof el.ownerDocument.defaultView.SVGElement) return "all";
    if (t.includes("-") && !el.shadowRoot) return "all";
    for (const pseudo of ["::before", "::after"]) {
      const st = getComputedStyle(el, pseudo);
      if (st.content === "none" || st.content === "normal" || st.opacity === "0") continue;
      if (st.content.includes("url(") || drawsBox(st)) return "all";
    }
    return drawsBox(getComputedStyle(el)) ? "box" : "nothing";
  }
  function drawsBox(st) {
    const clear = /^rgba\(.*, 0\)$|\/ 0\)$/.test(st.backgroundColor);
    if (!clear || st.backgroundImage !== "none" || (st.backdropFilter ?? "none") !== "none") return true;
    if (st.boxShadow.includes("inset")) return true;
    return [st.borderTopWidth, st.borderRightWidth, st.borderBottomWidth, st.borderLeftWidth].some((w) => parseFloat(w) > 4);
  }
  var Builder = class {
    ids;
    next;
    doc;
    focused;
    opacity = /* @__PURE__ */ new Map();
    paint = /* @__PURE__ */ new Map();
    open = /* @__PURE__ */ new Map();
    modals;
    /** Elements that are nodes of the snapshot; text under any other element belongs to its nearest one. */
    nodes = /* @__PURE__ */ new Set();
    emitted = /* @__PURE__ */ new Map();
    /** For each checkbox or radio that is hidden itself, what a person clicks. */
    standIns = /* @__PURE__ */ new Map();
    /** The last text node of each text in `emitted`, which can be several. */
    textEnds = /* @__PURE__ */ new Map();
    shadowRoots = [];
    /** The frames of the tree, in document order. */
    frames = [];
    constructor(doc, ids, next) {
      this.doc = doc;
      this.ids = ids;
      this.next = next;
      this.focused = deepActive(doc);
    }
    id(n) {
      let id = this.ids.get(n);
      if (!id) {
        id = `n${this.next.n++}`;
        this.ids.set(n, id);
      }
      return id;
    }
    build() {
      const win = this.doc.defaultView;
      const root = {
        id: "n0",
        role: "document",
        name: collapse(this.doc.title),
        states: [],
        actions: [],
        bounds: { x: 0, y: 0, ...viewportSize(this.doc) },
        owner: "page",
        children: []
      };
      this.ids.set(this.doc, "n0");
      this.emitted.set(this.doc, "n0");
      const html = this.doc.documentElement;
      if (!html) return root;
      this.findShadowRoots(html);
      const snapshot = snapshot_default(this.doc, { interestingOnly: false });
      this.collect(snapshot);
      root.children = this.children(snapshot, html, "n0", /* @__PURE__ */ new Map());
      return root;
    }
    /** Every open shadow root, so the probe can watch them for changes. */
    findShadowRoots(el) {
      if (el.shadowRoot) {
        this.shadowRoots.push(el.shadowRoot);
        for (const c of el.shadowRoot.children) this.findShadowRoots(c);
      }
      for (const c of el.children) this.findShadowRoots(c);
    }
    collect(n) {
      if (n.element) this.nodes.add(n.element);
      n.children.forEach((c) => this.collect(c));
    }
    /**
     * The rendered text nodes an element holds in the flat tree, stopping at
     * elements that are nodes of their own and skipping what is not rendered.
     * These are the candidates for the snapshot's text leaves under it.
     */
    texts(el, out = []) {
      for (const c of flatChildren(el)) {
        if (isText(c)) {
          if (collapse(c.data) && this.renderedText(c)) out.push(c);
        } else if (isElement3(c) && !this.nodes.has(c) && !unrendered(c)) {
          this.texts(c, out);
        }
      }
      return out;
    }
    renderedText(t) {
      const parent = t.parentElement;
      if (parent && getComputedStyle(parent).visibility !== "visible") return false;
      const range2 = this.doc.createRange();
      range2.selectNodeContents(t);
      return range2.getClientRects().length > 0;
    }
    /**
     * The tree nodes for a snapshot node's children. A plain unnamed wrapper
     * gives way to its own children, and texts side by side become one: a
     * framework keeps a text node for each value in a sentence. `fallbacks`
     * counts text leaves with no text node of their own per parent, to give
     * them ids that do not shift when a sibling comes or goes.
     */
    children(n, el, parentId, fallbacks) {
      const candidates = this.texts(el);
      const out = [];
      const rest = [...n.children];
      for (let c = rest.shift(); c; c = rest.shift()) {
        if (c.element) {
          const own = this.element(c, c.element);
          if (own) out.push(own);
          else out.push(...this.children(c, c.element, parentId, fallbacks));
          continue;
        }
        const at = candidates.findIndex((t) => collapse(t.data) === c.name);
        const text = at >= 0 ? candidates.splice(0, at + 1)[at] : void 0;
        const key = `${parentId}.t.${c.name}`;
        const k = fallbacks.get(key) ?? 0;
        if (!text) fallbacks.set(key, k + 1);
        let said2 = text?.data ?? c.name;
        let end = text;
        while (end) {
          const next = candidates[0];
          const more = next && textAfter(end, next);
          if (!more || rest[0]?.element || rest[0]?.name !== collapse(next.data)) break;
          said2 += more;
          end = next;
          candidates.shift();
          rest.shift();
        }
        out.push(this.text(collapse(said2), text, end, el, `${key}.${k}`));
      }
      return out;
    }
    /** Its name, which for a definition is its term, before a mere tooltip. */
    nameOf(n, el, role) {
      if (role !== "definition" || tag(el) !== "dd") return n.name;
      const own = n.name && (el.hasAttribute("aria-label") || el.hasAttribute("aria-labelledby"));
      return own ? n.name : collapse(termsOf(el)) || n.name;
    }
    /** The tree node for an element, or null for a plain unnamed wrapper. */
    element(n, el) {
      let role = n.role;
      let value = n.value;
      let leaf = false;
      if (isFileInput(el)) {
        role = "button";
      } else if (isFrame(el)) {
        if (PLAIN.has(role)) role = "iframe";
        this.frames.push(el);
        leaf = true;
      } else if (PLAIN.has(role)) {
        if (isEditableRoot(el)) {
          role = "textbox";
          value = collapse(el.innerText);
          leaf = true;
        } else if (tag(el) === "input") {
          role = "textbox";
          value = el.value;
          leaf = true;
        } else if (!n.name) {
          return null;
        }
      }
      let boxes;
      if (getComputedStyle(el).display === "contents") {
        const range2 = this.doc.createRange();
        range2.selectNodeContents(el);
        boxes = [...range2.getClientRects()];
      } else {
        boxes = [...el.getClientRects()];
      }
      let r = boxes.length ? union(boxes) : el.getBoundingClientRect();
      let hidden = this.hiddenAt(el, boxes, [el]);
      const standIn = mayBeDrawnByPage(el) && (hidden || isCutAway(el, r)) ? this.standIn(el) : void 0;
      if (standIn) {
        this.standIns.set(el, standIn.node);
        r = standIn.box;
        hidden = false;
      }
      const node = {
        id: this.id(el),
        role,
        name: this.nameOf(n, el, role),
        states: statesOf(el, role, n.states, hidden, this.focused),
        actions: actionsOf(el, role),
        bounds: boundsOf(r),
        children: []
      };
      if (value !== void 0) node.value = value;
      this.emitted.set(el, node.id);
      if (!leaf) node.children = this.children(n, el, node.id, /* @__PURE__ */ new Map());
      return node;
    }
    /** The tree node for the text from `t` to `end`, which are side by side. */
    text(name, t, end, holder, fallbackId) {
      let boxes = [];
      let r;
      let hidden = false;
      if (t && end) {
        const range2 = this.doc.createRange();
        range2.setStart(t, 0);
        range2.setEnd(end, end.length);
        boxes = [...range2.getClientRects()];
        r = range2.getBoundingClientRect();
        const parent = flatParent(t);
        const owner = parent && isElement3(parent) ? parent : holder;
        const self = t.parentElement && t.parentElement !== owner ? [owner, t.parentElement] : [owner];
        hidden = this.hiddenAt(owner, boxes, self, t);
      } else {
        const boxes2 = [...holder.getClientRects()];
        r = holder.getBoundingClientRect();
        hidden = this.hiddenAt(holder, boxes2, [holder]);
      }
      const node = {
        id: t ? this.id(t) : fallbackId,
        role: "text",
        name,
        states: hidden ? ["hidden"] : [],
        actions: [],
        bounds: boundsOf(r),
        children: []
      };
      if (t && end) {
        this.emitted.set(t, node.id);
        this.textEnds.set(t, end);
      }
      return node;
    }
    /** Whether a flat-tree ancestor of the element is fully transparent. */
    inTransparent(el) {
      const parent = flatParent(el);
      return parent !== null && isElement3(parent) && this.transparent(parent);
    }
    /** Whether the element or a flat-tree ancestor is fully transparent. */
    transparent(el) {
      if (!el) return false;
      const cached = this.opacity.get(el);
      if (cached !== void 0) return cached;
      const t = parseFloat(getComputedStyle(el).opacity) === 0 || this.inTransparent(el);
      this.opacity.set(el, t);
      return t;
    }
    /**
     * What a page draws in place of a transparent control at `r`: something
     * beside it of about its size and in the same place, or an element beside
     * or around it that draws such a thing in its `::before` or `::after`.
     */
    drawnFor(el, r) {
      const parent = el.parentElement;
      if (!parent) return void 0;
      const fits = (width, height) => width > 0 && height > 0 && width <= r.width * DRAWN_SCALE && height <= r.height * DRAWN_SCALE;
      return [parent, ...parent.querySelectorAll("*")].find((e) => {
        if (e === el || this.transparent(e)) return false;
        const st = getComputedStyle(e);
        if (st.visibility !== "visible") return false;
        const box = e.getBoundingClientRect();
        const there = box.left < r.right && box.right > r.left && box.top < r.bottom && box.bottom > r.top;
        if (e !== parent && there && fits(box.width, box.height) && (/^(svg|img)$/.test(tag(e)) || drawsAnything(st))) {
          return true;
        }
        return ["::before", "::after"].some((pseudo) => {
          const drawn = getComputedStyle(e, pseudo);
          if (drawn.content === "none" || drawn.content === "normal" || drawn.opacity === "0") return false;
          return fits(parseFloat(drawn.width), parseFloat(drawn.height)) && drawsAnything(drawn);
        });
      });
    }
    /**
     * What a person sees and clicks for a control that is hidden itself: what
     * its label draws, or else the label's words. If something lies over all of
     * them, the first, so that a press can say what.
     */
    standIn(el) {
      let covered;
      for (const label of el.labels ?? []) {
        const parts = this.partsOf(label, el);
        for (const part of [...parts.filter((p) => isElement3(p.node)), ...parts.filter((p) => isText(p.node))]) {
          if (this.canClick(part.box, el)) return part;
          covered ??= part;
        }
      }
      return covered;
    }
    /** What a person sees in `n`, a label of `el`: drawings without words, and words. */
    partsOf(n, el, out = []) {
      if (n === el) return out;
      if (isText(n)) {
        const parent = flatParent(n);
        if (!collapse(n.data) || !parent || !isElement3(parent) || !this.renderedText(n)) return out;
        const st2 = getComputedStyle(parent);
        if (st2.visibility !== "visible" || CLEAR.test(st2.color)) return out;
        const range2 = this.doc.createRange();
        range2.selectNodeContents(n);
        const self = n.parentElement && n.parentElement !== parent ? [parent, n.parentElement] : [parent];
        if (!this.hiddenAt(parent, [...range2.getClientRects()], self, n)) out.push({ node: n, box: range2.getBoundingClientRect() });
        return out;
      }
      if (!isElement3(n) || /^(script|style|template)$/.test(tag(n))) return out;
      const st = getComputedStyle(n);
      if (st.display === "none" || st.contentVisibility === "hidden") return out;
      const boxes = [...n.getClientRects()];
      const box = n.getBoundingClientRect();
      if (boxes.length > 0 && st.overflow !== "visible" && isCutAway(n, box)) return out;
      if (st.visibility === "visible" && !collapse(n.textContent ?? "") && draws(n) && !this.hiddenAt(n, boxes, [n])) {
        out.push({ node: n, box });
      }
      for (const c of flatChildren(n)) this.partsOf(c, el, out);
      return out;
    }
    /** Whether a click somewhere in `box` is one on `el`, as far as the window shows it. */
    canClick(box, el) {
      const { width, height } = viewportSize(this.doc);
      let inView = false;
      for (const [fx, fy] of SAMPLES) {
        const x = box.x + box.width * fx;
        const y = box.y + box.height * fy;
        if (x < 0 || y < 0 || x >= width || y >= height) continue;
        inView = true;
        const hit = deepElementFromPoint(this.doc, x, y);
        if (hit && clickReaches(hit, el)) return true;
      }
      return !inView;
    }
    /**
     * Rendered but not really visible: zero size, transparent, inert, placed
     * off the page, clipped away by an overflow container, or covered at every
     * sample point by something that paints. `boxes` are the element's client rects (several when
     * inline content wraps); `self` is what a hit-test must land in. `from` is
     * the node itself, if that is a text in `el`.
     */
    hiddenAt(el, boxes, self, from = el) {
      const sized = boxes.filter((b) => b.width > 0 && b.height > 0);
      if (sized.length === 0) return true;
      if (this.transparent(el)) {
        const drawn = mayBeDrawnByPage(el) && !this.inTransparent(el) && this.drawnFor(el, union(sized));
        return !drawn || this.hiddenAt(drawn, [...drawn.getClientRects()], [drawn, el]);
      }
      if (el.closest("[inert]")) return true;
      const win = this.doc.defaultView;
      const r = union(sized);
      const kept = keptBy(this.doc, from, r, (panel) => this.isOpen(panel));
      if (!kept) return true;
      if (kept.right + win.scrollX <= 0 || kept.bottom + win.scrollY <= 0) return true;
      if (kept !== r) return false;
      if (getComputedStyle(el).pointerEvents === "none") return false;
      const { width, height } = viewportSize(this.doc);
      let inView = false;
      for (const b of sized) {
        for (const [fx, fy] of SAMPLES) {
          const x = b.x + b.width * fx;
          const y = b.y + b.height * fy;
          if (x < 0 || y < 0 || x >= width || y >= height) continue;
          inView = true;
          if (this.seenAt(x, y, self)) return false;
        }
      }
      if (!inView) return false;
      const seen = uncut(this.doc, from, { left: 0, top: 0, right: width, bottom: height });
      for (const b of sized) {
        const left = Math.max(b.left, seen.left);
        const top = Math.max(b.top, seen.top);
        const w = Math.min(b.right, seen.right) - left;
        const h = Math.min(b.bottom, seen.bottom) - top;
        if (w < 1 || h < 1 || w === b.width && h === b.height) continue;
        if (SAMPLES.some(([fx, fy]) => this.seenAt(left + w * fx, top + h * fy, self))) return false;
      }
      return true;
    }
    isOpen(panel) {
      let open = this.open.get(panel);
      if (open === void 0) this.open.set(panel, open = isTurnable(this.doc, panel, this.modals ??= [...this.doc.querySelectorAll(":modal")]));
      return open;
    }
    /** Whether `self` is what can be seen at a point of the viewport. */
    seenAt(x, y, self) {
      const hit = deepElementFromPoint(this.doc, x, y);
      if (self.some((s) => contains(s, hit))) return true;
      if (!hit || this.paintsAt(hit, x, y)) return false;
      return this.showsThrough(this.doc.elementsFromPoint(x, y), x, y, self) === true;
    }
    /**
     * Whether `self` can be seen at a point through what lies over it there,
     * such as a link stretched over its card, or an empty layer that catches
     * clicks. Undefined when `there`, topmost first, has nothing that settles it.
     */
    showsThrough(there, x, y, self, within = []) {
      const inside2 = /* @__PURE__ */ new Map();
      for (const [i, e] of there.entries()) {
        const shadow = e.shadowRoot;
        if (shadow && !within.includes(shadow)) {
          let left = inside2.get(shadow);
          if (!left) inside2.set(shadow, left = shadow.elementsFromPoint(x, y));
          const more = left.every((l) => l.getRootNode() === shadow) && there.includes(e, i + 1);
          const run = left.splice(0, more ? 1 : left.length);
          const inner = this.showsThrough(run, x, y, self, [...within, shadow]);
          if (inner !== void 0) return inner;
          if (more) continue;
        }
        if (self.some((s) => contains(s, e))) return true;
        if (this.paintsAt(e, x, y)) return false;
      }
      return void 0;
    }
    paintsAt(el, x, y) {
      if (this.transparent(el)) return false;
      let paint = this.paint.get(el);
      if (paint === void 0) this.paint.set(el, paint = paintOf(el));
      if (paint !== "box") return paint === "all";
      return [...el.getClientRects()].some((b) => x >= b.left && x < b.right && y >= b.top && y < b.bottom);
    }
  };
  function canChoose(option, select) {
    const win = select.ownerDocument.defaultView;
    const listed = (el) => !el || win.getComputedStyle(el).display !== "none";
    return !select.matches(":disabled") && !option.matches(":disabled") && listed(option) && listed(option.closest("optgroup"));
  }
  var KEYS = { down: "", up: "", right: "", enter: "", home: "", end: "" };
  var Choices = class {
    #win;
    #firefox;
    #mac;
    #begun;
    /** Whether the page is not to hear that the focus goes and comes back. */
    #unheard = false;
    constructor(win) {
      this.#win = win;
      this.#firefox = "mozInnerScreenX" in win;
      this.#mac = win.navigator.platform.startsWith("Mac");
      for (const type of ["blur", "focusout", "focus", "focusin"]) {
        win.addEventListener(type, (e) => this.#unheard && e.stopImmediatePropagation(), true);
      }
      win.addEventListener("input", (e) => {
        const begun = this.#begun;
        if (!e.isTrusted || !begun || begun.done || e.composedPath()[0] !== begun.select) return;
        if (begun.select.selectedOptions[0] !== begun.option) return;
        begun.done = true;
        begun.mark?.();
      }, true);
      win.addEventListener("keydown", (e) => {
        if (e.isTrusted && e.composedPath()[0] === this.#begun?.select && !this.#stand()) e.preventDefault();
      });
    }
    begin(select, option, mark) {
      const already = option.selected;
      const drawn = this.#win.getComputedStyle(select, "::picker(select)").getPropertyValue("appearance") === "base-select";
      const shut = !isOpen(select) || !drawn && (this.#firefox || this.#mac);
      this.#begun = { select, option, index: option.index, before: select.selectedIndex, done: already, shut, mark };
      if (!shut) {
        const keys = [...already ? [] : keysTo(select, option), KEYS.enter];
        return { keys, marks: (drawn ? keys.length : 0) + (already ? 0 : 1) };
      }
      this.shut(select);
      if (already) return { keys: [], marks: 0 };
      select.addEventListener("keydown", () => this.#stand(), { once: true });
      return { keys: [this.#keyOn(option)], marks: 2 };
    }
    end() {
      const begun = this.#begun;
      if (!begun) return false;
      this.#begun = void 0;
      const { select, before, done } = begun;
      if (isOpen(select)) this.shut(select);
      if (begun.shut && !done && select.selectedIndex === this.#standFor(begun)) select.selectedIndex = before;
      return done;
    }
    /**
     * The key that goes on to `option` with the list shut. Up and down open the
     * list on a Mac. In Chrome no arrow does anything else there, but a letter
     * goes on to the next option that starts with it.
     */
    #keyOn(option) {
      if (this.#firefox) return KEYS.right;
      if (!this.#mac) return KEYS.down;
      const [first] = option.label.trim();
      return first ?? KEYS.end;
    }
    /** Where that key goes on to `option` from. A letter goes from the last option on to the first. */
    #standFor({ select, index }) {
      return index === 0 && this.#mac && !this.#firefox ? select.length - 1 : index - 1;
    }
    /** Has the `<select>` stand there. Says no if the option is not there any more. */
    #stand() {
      const begun = this.#begun;
      if (!begun?.shut || begun.done) return true;
      const { select, option, index } = begun;
      const now = select.options[index];
      if (now?.label !== option.label || !canChoose(now, select)) return false;
      begun.option = now;
      select.selectedIndex = this.#standFor(begun);
      return true;
    }
    /** Shuts what the browser opened for a control, with the focus on it. If it was there, the page hears nothing. */
    shut(select) {
      this.#unheard = select.getRootNode().activeElement === select;
      try {
        if (this.#unheard) select.blur();
        select.focus({ preventScroll: true });
      } finally {
        this.#unheard = false;
      }
    }
  };
  function keysTo(select, option) {
    const others = [...select.options].filter((other) => canChoose(other, select));
    const to = others.indexOf(option);
    const last = others.length - 1;
    const ways = [
      [KEYS.home, ...Array(to).fill(KEYS.down)],
      [KEYS.end, ...Array(last - to).fill(KEYS.up)]
    ];
    const from = others.indexOf(select.options[select.selectedIndex]);
    if (from >= 0) ways.unshift(Array(Math.abs(to - from)).fill(to < from ? KEYS.up : KEYS.down));
    return ways.reduce((best, way) => way.length < best.length ? way : best);
  }
  function isOpen(select) {
    try {
      return select.matches(":open");
    } catch {
      return false;
    }
  }
  function createTreeProbe(doc, send, from) {
    const win = doc.defaultView;
    const ids = /* @__PURE__ */ new WeakMap();
    const counter = { n: from?.n ?? 1 };
    const observed = /* @__PURE__ */ new WeakSet();
    const observer = new win.MutationObserver(schedule);
    const options = { subtree: true, childList: true, attributes: true, characterData: true };
    let emitted = /* @__PURE__ */ new Map();
    let textEnds = /* @__PURE__ */ new Map();
    let byId = /* @__PURE__ */ new Map();
    let standIns = /* @__PURE__ */ new Map();
    let frames = [];
    let version = (from?.version ?? 0) + 1;
    let current = build();
    let pending;
    function build() {
      const b = new Builder(doc, ids, counter);
      const root = b.build();
      emitted = b.emitted;
      standIns = b.standIns;
      frames = b.frames;
      textEnds = b.textEnds;
      byId = new Map([...emitted].map(([n, id]) => [id, n]));
      for (const sr of send ? b.shadowRoots : []) {
        if (!observed.has(sr)) {
          observed.add(sr);
          observer.observe(sr, options);
          sr.addEventListener("scroll", schedule, true);
        }
      }
      return root;
    }
    function flush() {
      if (pending !== void 0) {
        win.clearTimeout(pending);
        pending = void 0;
      }
      const next = build();
      const diff = diffTrees(version, version + 1, current, next);
      current = next;
      if (diff.ops.length) {
        version += 1;
        send?.({ type: "tree.diff", diff });
      }
    }
    function schedule() {
      if (pending === void 0) pending = win.setTimeout(flush, 0);
    }
    const choices = new Choices(win);
    const filler = new Filler(win, (input) => isOpen(input) && choices.shut(input));
    if (send) observer.observe(doc, options);
    const docEvents = [
      "input",
      "change",
      "focusin",
      "focusout",
      "scroll",
      "toggle",
      "pointerover",
      "pointerout",
      "transitionstart",
      "transitionend",
      "animationstart",
      "animationend",
      "load"
    ];
    if (send) {
      for (const e of docEvents) doc.addEventListener(e, schedule, true);
      win.addEventListener("resize", schedule);
      doc.fonts?.addEventListener("loadingdone", schedule);
    }
    const textAt = (el, x, y) => {
      const held = [...el.childNodes];
      for (let root = el.getRootNode(); root instanceof ShadowRoot; root = root.host.getRootNode()) {
        const slotted = [...root.host.childNodes].filter((t) => el.contains(t.assignedSlot));
        held.push(...slotted);
      }
      for (const t of held) {
        const end = textEnds.get(t);
        if (!end) continue;
        const range2 = doc.createRange();
        range2.setStart(t, 0);
        range2.setEnd(end, end.length);
        const at = (r) => x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        if ([...range2.getClientRects()].some(at)) return emitted.get(t);
      }
      return void 0;
    };
    return {
      identify(elements, browser) {
        return elements.map((el) => ({
          id: emitted.get(el) ?? null,
          label: collapse(el.getAttribute("aria-label") ?? el.textContent ?? "").slice(0, 80),
          explained: emitted.has(el) ? null : (browser === "firefox" ? firefoxOnly(el) : null) ?? browserOnly(el, browser)
        }));
      },
      explain(id, role, kind, hidden, browser, name) {
        const n = byId.get(id);
        return n && isElement3(n) ? departure(n, role, kind, hidden, browser, name) : null;
      },
      snapshot() {
        flush();
        const root = structuredClone(current);
        if (frames.length === 0) return { version, root };
        return { version, root, frames: frames.map((el) => ({ node: emitted.get(el), ...placeOf(el) })) };
      },
      windows: () => frames.map((el) => el.contentWindow),
      doc,
      reached: () => ({ n: counter.n, version }),
      hitTest(x, y, node) {
        flush();
        const el = deepElementFromPoint(doc, x, y);
        if (!el) return null;
        const aim = node === void 0 ? void 0 : byId.get(node);
        if (aim && isElement3(aim) && mayBeDrawnByPage(aim) && clickReaches(el, aim)) return node;
        const text = textAt(el, x, y);
        if (text) return text;
        for (let n = el; n; n = flatParent(n)) {
          const id = emitted.get(n);
          if (id) return id;
        }
        return current.id;
      },
      wheel(id, part) {
        flush();
        let n = byId.get(id);
        if (!n) return null;
        n = standIns.get(n) ?? n;
        if (part) return wheelTowards(doc, n, new DOMRect(part.x, part.y, part.width, part.height));
        if (isElement3(n) && getComputedStyle(n).display !== "contents") return wheelTowards(doc, n, n.getBoundingClientRect());
        const range2 = doc.createRange();
        range2.selectNodeContents(n);
        return wheelTowards(doc, n, range2.getBoundingClientRect());
      },
      attributes(id, names) {
        const n = byId.get(id);
        if (!n?.isConnected) return null;
        return isElement3(n) ? Object.fromEntries(names.map((name) => [name, n.getAttribute(name)])) : {};
      },
      texts(ids2) {
        return ids2.map((id) => {
          const n = byId.get(id);
          return n?.isConnected ? said(n) : null;
        });
      },
      choose(id, mark) {
        const option = byId.get(id);
        if (!option?.isConnected || !isElement3(option) || tag(option) !== "option") return null;
        const select = option.closest("select");
        if (!select || !canChoose(option, select)) return null;
        return choices.begin(select, option, mark);
      },
      chosen: () => choices.end(),
      fill(id, text, locale) {
        const n = byId.get(id);
        return filler.begin(n && isElement3(n) ? n : null, deepActive(doc), text, locale);
      },
      filled: () => filler.end(),
      stop() {
        observer.disconnect();
        for (const e of docEvents) doc.removeEventListener(e, schedule, true);
        win.removeEventListener("resize", schedule);
        doc.fonts?.removeEventListener("loadingdone", schedule);
        if (pending !== void 0) win.clearTimeout(pending);
      }
    };
  }
  function walk(n, out = []) {
    out.push(n);
    for (const c of n.children) walk(c, out);
    return out;
  }
  function uniqueIds(root) {
    const ids = /* @__PURE__ */ new Set();
    for (const n of walk(root)) {
      if (ids.has(n.id)) throw new Error(`node id ${n.id} appears more than once in the tree`);
      ids.add(n.id);
    }
    return ids;
  }
  function parents(root) {
    const out = /* @__PURE__ */ new Map();
    const go = (n, p) => {
      out.set(n.id, p);
      for (const c of n.children) go(c, n.id);
    };
    go(root, null);
    return out;
  }
  function sameBounds(a, b) {
    return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
  }
  function sameList(a, b) {
    return a.length === b.length && a.every((x, i) => x === b[i]);
  }
  function longestIncreasing(xs) {
    const tails = [];
    const prev = [];
    xs.forEach((x, i) => {
      let lo = 0;
      let hi = tails.length;
      while (lo < hi) {
        const mid = lo + hi >> 1;
        if (xs[tails[mid]] < x) lo = mid + 1;
        else hi = mid;
      }
      prev[i] = lo > 0 ? tails[lo - 1] : void 0;
      tails[lo] = i;
    });
    const keep = /* @__PURE__ */ new Set();
    for (let at = tails.at(-1); at !== void 0; at = prev[at]) keep.add(at);
    return keep;
  }
  function changed(o, n) {
    const f = {};
    if (o.role !== n.role) f.role = n.role;
    if (o.name !== n.name) f.name = n.name;
    if (o.value !== n.value && n.value !== void 0) f.value = n.value;
    if (!sameList(o.states, n.states)) f.states = [...n.states];
    if (!sameList(o.actions, n.actions)) f.actions = [...n.actions];
    if (!sameBounds(o.bounds, n.bounds)) f.bounds = { ...n.bounds };
    return Object.keys(f).length ? f : void 0;
  }
  function diffTrees(from, to, old, next) {
    if (old.id !== next.id) throw new Error(`cannot diff trees with different roots (${old.id} and ${next.id})`);
    uniqueIds(old);
    uniqueIds(next);
    const oldParents = parents(old);
    const newParents = parents(next);
    const oldNodes = new Map(walk(old).map((n) => [n.id, n]));
    const replaced = /* @__PURE__ */ new Set();
    const mark = (n) => {
      const o = oldNodes.get(n.id);
      if (o) {
        if (o.value !== void 0 && n.value === void 0 || o.owner !== n.owner || oldParents.get(n.id) !== newParents.get(n.id)) {
          replaced.add(n.id);
        }
        const kept = n.children.map((c) => c.id).filter((id) => oldParents.get(id) === n.id);
        const oldPos = new Map(o.children.map((c, i) => [c.id, i]));
        const stay = longestIncreasing(kept.map((id) => oldPos.get(id)));
        kept.forEach((id, i) => {
          if (!stay.has(i)) replaced.add(id);
        });
      }
      n.children.forEach(mark);
    };
    mark(next);
    if (replaced.has(next.id)) throw new Error(`the root ${next.id} changed in a way a diff cannot say`);
    const ops = [];
    const removes = (o) => {
      for (const c of o.children) {
        if (!newParents.has(c.id) || replaced.has(c.id)) ops.push({ op: "remove", id: c.id });
        else removes(c);
      }
    };
    const addsAndChanges = (n) => {
      const o = oldNodes.get(n.id);
      const fields = o && changed(o, n);
      if (fields) ops.push({ op: "change", id: n.id, fields });
      n.children.forEach((c, index) => {
        if (!oldNodes.has(c.id) || replaced.has(c.id)) {
          ops.push({ op: "add", parent: n.id, index, node: structuredClone(c) });
        } else addsAndChanges(c);
      });
    };
    removes(old);
    addsAndChanges(next);
    return { from_version: from, to_version: to, ops };
  }
  function findIn(n, id) {
    if (n.id === id) return n;
    for (const c of n.children) {
      const f = findIn(c, id);
      if (f) return f;
    }
    return void 0;
  }
  function applyDiff(root, diff) {
    const r = structuredClone(root);
    const ids = uniqueIds(r);
    for (const op of diff.ops) {
      if (op.op === "add") {
        const p = findIn(r, op.parent);
        if (!p) throw new Error(`add: no parent ${op.parent}`);
        if (op.index > p.children.length) throw new Error(`add: index ${op.index} is past the end of ${op.parent}`);
        for (const n of walk(op.node)) {
          if (ids.has(n.id)) throw new Error(`add: node id ${n.id} is already in the tree`);
          ids.add(n.id);
        }
        p.children.splice(op.index, 0, structuredClone(op.node));
      } else if (op.op === "remove") {
        if (op.id === r.id) throw new Error("remove: the root cannot be removed");
        const take = (n) => {
          const i = n.children.findIndex((c) => c.id === op.id);
          if (i >= 0) return n.children.splice(i, 1)[0];
          for (const c of n.children) {
            const t = take(c);
            if (t) return t;
          }
          return void 0;
        };
        const gone = take(r);
        if (!gone) throw new Error(`remove: no node ${op.id}`);
        for (const n of walk(gone)) ids.delete(n.id);
      } else {
        const n = findIn(r, op.id);
        if (!n) throw new Error(`change: no node ${op.id}`);
        Object.assign(n, structuredClone(op.fields));
      }
    }
    return r;
  }
  return __toCommonJS(tree_exports);
})();
