"use strict";

const NATIVE_TRACE_MARKER = "codex-linux-selected-text-more-details:native-trace";
const NATIVE_TRACE_HELPER_MARKER = "codex-linux-selected-text-more-details:native-trace-helper";
// The Quick Chat runtime lives in another rspack module; it publishes its
// trace registry under this global symbol when that module evaluates.
const REGISTRY = 'globalThis[Symbol.for("codex-linux.selected-text-more-details")]';
const IDENT = "[A-Za-z_$][\\w$]*";
const TRACE = "codexLinuxQuickChatNativeTrace";
const WRAP = "codexLinuxQuickChatTraceCallback";
const CALLBACKS = {
  onPrepareRequestStart: "prepare-request-start",
  onRequestStart: "request-start",
  onResponse: "response-headers",
  onTiming: "timing",
  onStreamData: "stream-data",
  onComplete: "stream-complete",
  onTransportClose: "transport-close",
  onError: "stream-error",
  onRecoverableError: "recoverable-error",
};

function unique(source, expression, label) {
  const matches = [...source.matchAll(new RegExp(expression, "gu"))];
  if (matches.length !== 1) throw new Error(`Expected one ${label}, found ${matches.length}`);
  return matches[0];
}

// These callback options contain nested arrow bodies. Stop only at an object
// property separator, preserving the original callback expression verbatim.
function properties(source) {
  const result = new Map();
  let streamHandlers = null;
  let cursor = 1;
  while (cursor < source.length - 1) {
    const spread = new RegExp(`^\\.\\.\\.(${IDENT})\\.streamHandlers,`, "u").exec(source.slice(cursor));
    if (spread != null) {
      if (streamHandlers != null) throw new Error("Unknown native stream option shape");
      cursor += spread[0].length;
      streamHandlers = { end: cursor, value: `${spread[1]}.streamHandlers.onStreamData` };
      continue;
    }
    const key = /^([A-Za-z_$][\w$]*):/u.exec(source.slice(cursor));
    if (key == null || result.has(key[1])) throw new Error("Unknown native stream option shape");
    const start = cursor + key[0].length;
    let quote = null;
    let escaped = false;
    let depth = 0;
    cursor = start;
    for (; cursor < source.length - 1; cursor += 1) {
      const char = source[cursor];
      if (quote != null) {
        if (escaped) escaped = false;
        else if (char === "\\") escaped = true;
        else if (char === quote) quote = null;
      } else if (["'", '"', "`"].includes(char)) quote = char;
      else if (["(", "[", "{"].includes(char)) depth += 1;
      else if ([")", "]", "}"].includes(char)) depth -= 1;
      else if (char === "," && depth === 0) break;
    }
    if (depth !== 0 || quote != null) throw new Error("Unbalanced native stream callback");
    result.set(key[1], { start, end: cursor, value: source.slice(start, cursor) });
    cursor += 1;
  }
  result.streamHandlers = streamHandlers;
  return result;
}

// `wrap` marks each inserted text so the caller can restore upstream bytes.
function patchNativeSenderTrace(dispatch, wrap = (text) => text) {
  const { findMatchingBrace } = require("../../../scripts/patches/lib/minified-js.js");
  const source = dispatch.source;
  const header = unique(source, `^(?:async )?function ${dispatch.name.replace(/\$/gu, "\\$")}\\((${IDENT}),(${IDENT})\\)\\{`, "native sender header");
  // The stream call may follow earlier declarators of the same `let`
  // statement (`let s={...},o=await ...`); the trace event precedes the statement.
  const call = unique(source, `let (?:[^;]*?,)?(${IDENT})=await (${IDENT})\\.get\\(${IDENT}(?:\\.${IDENT})?\\)\\.startCompletionStream\\(\\{`, "native completion stream call");
  if (call[2] !== header[1]) throw new Error("Native stream scope changed");
  const optionsStart = call.index + call[0].lastIndexOf("{");
  const optionsEnd = findMatchingBrace(source, optionsStart);
  if (optionsEnd < 0) throw new Error("Missing native stream options");
  const options = source.slice(optionsStart, optionsEnd + 1);
  const fields = properties(options);
  if (fields.streamHandlers == null) throw new Error("Native stream handler spread changed");
  if (fields.get("onStreamData") == null) {
    fields.set("onStreamData", { start: fields.streamHandlers.end, end: fields.streamHandlers.end,
      value: fields.streamHandlers.value, property: "onStreamData:" });
  }
  if (fields.get("assertRequestCurrent") == null || fields.get("request") == null) {
    throw new Error("Native stream request contract changed");
  }
  const marked = source.includes(NATIVE_TRACE_MARKER);
  const pending = unique(options, `inFlightPrepared:(${IDENT})\\.inFlightPrepared`, "native prepared cache")[1];
  const setup = wrap(`/*${NATIVE_TRACE_MARKER}*/const ${TRACE}=${REGISTRY}?.traceFor?.(${header[1]},${header[2]}.conversationId);${TRACE}?.event("native-sender-entered");`);
  const creating = wrap(`${TRACE}?.event("native-stream-create",{cacheStatus:${pending}.cacheStatus,prepareState:${pending}.clientPrepareState,preparePending:${pending}.inFlightPrepared!=null});`);
  const edits = [];
  for (const [key, phase] of Object.entries(CALLBACKS)) {
    const field = fields.get(key);
    if (field == null) throw new Error(`Missing native ${key} callback`);
    const prefix = wrap(`${WRAP}(${TRACE},${JSON.stringify(phase)},`);
    const suffix = wrap(")");
    if (marked) {
      if (!field.value.startsWith(prefix) || !field.value.endsWith(suffix)) throw new Error(`Incomplete native ${key} trace`);
    } else {
      edits.push({ start: optionsStart + field.start, end: optionsStart + field.end,
        value: field.property == null
          ? prefix + field.value + suffix
          : wrap(`${field.property}${WRAP}(${TRACE},${JSON.stringify(phase)},${field.value}),`) });
    }
  }
  const messages = [...source.matchAll(new RegExp(`(${IDENT})\\.onModelMessage\\((${IDENT}(?:\\.${IDENT})*)\\)`, "gu"))];
  if (messages.length !== 2) throw new Error("Native model-message hooks changed");
  for (const match of messages) {
    const wrapped = `${wrap(`(${TRACE}?.modelMessage(${match[2]}),`)}${match[0]}${wrap(")")}`;
    if (marked) {
      if (!source.includes(wrapped)) throw new Error("Incomplete native model-message trace");
    } else edits.push({ start: match.index, end: match.index + match[0].length, value: wrapped });
  }
  if (marked) {
    if (source.split(NATIVE_TRACE_MARKER).length !== 2 || !source.includes(setup) ||
        !source.includes(creating + call[0])) throw new Error("Incomplete native sender trace");
    return { source, applied: true };
  }
  if (source.includes(TRACE) || source.includes(WRAP)) throw new Error("Mixed native sender trace");
  edits.push({ start: header[0].length, end: header[0].length, value: setup });
  edits.push({ start: call.index, end: call.index, value: creating });
  let result = source;
  for (const edit of edits.sort((a, b) => b.start - a.start)) {
    result = result.slice(0, edit.start) + edit.value + result.slice(edit.end);
  }
  return { source: result, applied: false };
}

function traceRuntimeSource() {
  return `
var codexLinuxQuickChatTraces = new WeakMap();
let codexLinuxQuickChatTraceSequence = 0;
function codexLinuxQuickChatTraceFor(scope, conversationId) {
  return codexLinuxQuickChatTraces?.get(scope)?.get(conversationId);
}
function codexLinuxQuickChatAttachTrace(scope, conversationId, trace) {
  let traces=codexLinuxQuickChatTraces.get(scope);
  if(traces==null){traces=new Map();codexLinuxQuickChatTraces.set(scope,traces);}
  traces.set(conversationId,trace);
  return()=>{if(traces.get(conversationId)===trace)traces.delete(conversationId);if(traces.size===0&&codexLinuxQuickChatTraces.get(scope)===traces)codexLinuxQuickChatTraces.delete(scope);};
}
function codexLinuxQuickChatCreateTrace(logger) {
  const traceNo=++codexLinuxQuickChatTraceSequence,startedAt=Date.now(),seen=new Set(),timingCounts=new Map();
  let events=0;
  const event=(phase,fields={})=>{
    try{
      if(events++>=48)return;
      const safe={traceNo,phase,elapsedMs:Math.max(0,Date.now()-startedAt)};
      for(const key of ["durationMs","httpStatus","eventCount","eventBytes"]){const value=fields[key];if(typeof value==="number"&&Number.isFinite(value)&&value>=0)safe[key]=Math.round(value);}
      for(const key of ["capable","loading","error","preparePending","isEventStream","hasConduitToken","hadPreviousConduitToken","queuedBehindOther","errorCodePresent"]){if(typeof fields[key]==="boolean")safe[key]=fields[key];}
      for(const [key,allowed] of [["cacheStatus",["missing","pending","scheduled","hit","in_flight"]],["prepareState",["none","sent","success","failure"]],["timingType",["integrity_prepare","conversation_prepare","stream_post"]],["headerSource",["stream_unprepared","prepared_in_flight","prepared"]],["reason",["done","eof","aborted","completed","interrupted","failed"]],["channel",["analysis","final","commentary"]]]){if(allowed.includes(fields[key]))safe[key]=fields[key];}
      logger?.info("[ui-tweaks] selected-text More details action",{safe,sensitive:{}});
    }catch{}
  };
  const once=(phase,fields)=>{if(!seen.has(phase)){seen.add(phase);event(phase,fields);}};
  return{event,modelMessage(message){try{if(message?.author?.role==="assistant")once("model-message-first",{channel:message.channel});}catch{}},callback(phase,value){
    try{
      if(phase==="timing"){
        const type=value?.type;if(!["integrity_prepare","conversation_prepare","stream_post"].includes(type))return;
        const count=timingCounts.get(type)??0;if(count>=4)return;timingCounts.set(type,count+1);
        event("native-timing",{timingType:type,durationMs:value.durationMs,headerSource:value.headerSource,hasConduitToken:value.hasConduitToken,hadPreviousConduitToken:value.hadPreviousConduitToken});
      }else if(phase==="stream-data")once("stream-data-first",{eventBytes:value?.eventBytes,eventCount:value?.eventCount});
      else if(phase==="response-headers")event(phase,{httpStatus:value?.status,isEventStream:value?.isEventStream});
      else if(phase==="stream-complete")once(phase,{reason:value?.reason});
      else if(phase==="stream-error"||phase==="recoverable-error")event(phase,{errorCodePresent:value?.errorCode!=null,httpStatus:value?.responseStatus});
      else event(phase);
    }catch{}
  }};
}
`;
}

// Appended to the native sender's module: the wrapper must be visible there.
function nativeTraceHelperSource() {
  return `\n/*${NATIVE_TRACE_HELPER_MARKER}*/function ${WRAP}(trace,phase,callback){` +
    "if(trace==null)return callback;" +
    "return function(...args){trace.callback(phase,args[0]);return typeof callback===\"function\"?Reflect.apply(callback,this,args):void 0;};}\n";
}

module.exports = { NATIVE_TRACE_MARKER, NATIVE_TRACE_HELPER_MARKER, nativeTraceHelperSource, patchNativeSenderTrace,
  traceRuntimeSource };
