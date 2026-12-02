#![cfg(all(feature = "native-webgl", target_os = "linux"))]

use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

fn runtime() -> ObscuraJsRuntime {
    assert_eq!(std::env::var("OBSCURA_WEBGL_ENABLE").as_deref(), Ok("1"));
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<html><body><canvas id='canvas' width='2' height='2'></canvas></body></html>"));
    runtime.set_url("http://example.com/");
    runtime.run_page_init();
    runtime
}

fn paired_runtime() -> ObscuraJsRuntime {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        globalThis.frame = document.createElement('iframe');
        document.body.appendChild(frame);
        globalThis.child = frame.contentWindow;
        globalThis.parentCanvas = document.getElementById('canvas');
        globalThis.childCanvas = child.document.createElement('canvas');
        childCanvas.width = childCanvas.height = 2;
        globalThis.parentGL = parentCanvas.getContext('webgl', {preserveDrawingBuffer:true});
        globalThis.childGL = childCanvas.getContext('webgl', {preserveDrawingBuffer:true});
        return [!!parentGL, !!childGL];
    })()"#).unwrap(), json!([true, true]));
    runtime
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn borrowed_webgl_methods_render_in_the_receiver_context() {
    let mut runtime = paired_runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const rows = [];
        for (const [api, gl, color] of [
            [WebGLRenderingContext.prototype, childGL, [1,0,0,1]],
            [child.WebGLRenderingContext.prototype, parentGL, [0,1,0,1]],
        ]) {
            api.clearColor.call(gl, ...color);
            api.clear.call(gl, gl.COLOR_BUFFER_BIT);
            const pixel = new Uint8Array(4);
            api.readPixels.call(gl, 0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
            rows.push([Array.from(pixel), api.getError.call(gl)]);
        }
        const parentPixel = new Uint8Array(4), childPixel = new Uint8Array(4);
        parentGL.readPixels(0,0,1,1,parentGL.RGBA,parentGL.UNSIGNED_BYTE,parentPixel);
        childGL.readPixels(0,0,1,1,childGL.RGBA,childGL.UNSIGNED_BYTE,childPixel);
        return [rows, Array.from(parentPixel), Array.from(childPixel)];
    })()"#).unwrap(), json!([[[[255,0,0,255],0],[[0,255,0,255],0]],[0,255,0,255],[255,0,0,255]]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_canvas_getter_preserves_identity_and_rejects_forged_receivers() {
    let mut runtime = paired_runtime();
    runtime.collect_garbage();
    assert_eq!(runtime.evaluate(r#"(() => {
        const getter = Object.getOwnPropertyDescriptor(WebGLRenderingContext.prototype, 'canvas').get;
        const childGetter = Object.getOwnPropertyDescriptor(child.WebGLRenderingContext.prototype, 'canvas').get;
        const typeError = fn => { try { fn(); return false; } catch(e) { return e instanceof TypeError; } };
        return [getter.call(parentGL) === parentCanvas, getter.call(childGL) === childCanvas,
            childGetter.call(parentGL) === parentCanvas, childGetter.call(childGL) === childCanvas,
            typeError(() => getter.call({canvas:parentCanvas})),
            typeError(() => getter.call(Object.create(parentGL))),
            typeError(() => getter.call(new Proxy(parentGL, {}))),
            typeError(() => getter.call(WebGLRenderingContext.prototype)),
            (() => {try {childGetter.call({});return false;} catch(e) {return e instanceof child.TypeError && !(e instanceof TypeError);}})()];
    })()"#).unwrap(), json!([true,true,true,true,true,true,true,true,true]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn borrowed_webgl_results_preserve_owner_objects_and_dictionary_method_realm() {
    let mut runtime = paired_runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const rows=[];
        for (const [api, gl, owner, methodRealm] of [
            [WebGLRenderingContext.prototype, childGL, child, globalThis],
            [child.WebGLRenderingContext.prototype, parentGL, globalThis, child],
        ]) {
            const clear=api.getParameter.call(gl,gl.COLOR_CLEAR_VALUE);
            const buffer=api.createBuffer.call(gl);
            api.bindBuffer.call(gl,gl.ARRAY_BUFFER,buffer);
            const binding=api.getParameter.call(gl,gl.ARRAY_BUFFER_BINDING);
            const attrs=api.getContextAttributes.call(gl);
            const extensions=api.getSupportedExtensions.call(gl);
            const program=api.createProgram.call(gl), shader=api.createShader.call(gl,gl.VERTEX_SHADER);
            api.attachShader.call(gl,program,shader);
            const attached=api.getAttachedShaders.call(gl,program);
            const precision=api.getShaderPrecisionFormat.call(gl,gl.VERTEX_SHADER,gl.HIGH_FLOAT);
            rows.push([clear instanceof owner.Float32Array, !(clear instanceof methodRealm.Float32Array),
                buffer instanceof owner.WebGLBuffer, !(buffer instanceof methodRealm.WebGLBuffer),
                binding===buffer, Object.getPrototypeOf(attrs)===methodRealm.Object.prototype,
                extensions instanceof owner.Array, attached instanceof owner.Array, attached[0]===shader,
                precision instanceof owner.WebGLShaderPrecisionFormat, api.getError.call(gl)]);
        }
        return rows;
    })()"#).unwrap(), json!([[true,true,true,true,true,true,true,true,true,true,0],[true,true,true,true,true,true,true,true,true,true,0]]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn borrowed_webgl_validation_uses_method_realm_and_preserves_author_exceptions() {
    let mut runtime = paired_runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const rows=[];
        for (const [api, gl, methodRealm, foreignGL] of [
            [WebGLRenderingContext.prototype, childGL, globalThis, parentGL],
            [child.WebGLRenderingContext.prototype, parentGL, child, childGL],
        ]) {
            const wrongKind=gl.createTexture(), foreignBuffer=foreignGL.createBuffer();
            const errors=[];
            for (const fn of [() => api.getParameter.call(gl),
                () => api.getParameter.call(gl,Symbol('pname')),
                () => api.getParameter.call({},gl.VERSION),
                () => api.bindBuffer.call(gl,gl.ARRAY_BUFFER,wrongKind)]) {
                try { fn(); errors.push(false); } catch(e) { errors.push(e instanceof methodRealm.TypeError); }
            }
            const author=[];
            for (const sentinel of [new RangeError('author range'), new TypeError('author type')]) {
                try { api.getParameter.call(gl,{valueOf(){throw sentinel}}); author.push(false); }
                catch(e) { author.push(e===sentinel); }
            }
            const before=api.getParameter.call(gl,gl.ARRAY_BUFFER_BINDING);
            api.bindBuffer.call(gl,gl.ARRAY_BUFFER,foreignBuffer);
            rows.push([errors,author,api.getError.call(gl),
                api.getParameter.call(gl,gl.ARRAY_BUFFER_BINDING)===before,api.getError.call(gl)]);
        }
        return rows;
    })()"#).unwrap(), json!([[[true,true,true,true],[true,true],1282,true,0],[[true,true,true,true],[true,true],1282,true,0]]));
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_private_records_do_not_use_author_replaced_weakmap_methods() {
    let mut runtime = paired_runtime();
    assert_eq!(runtime.evaluate(r#"(() => {
        const methods=[WeakMap.prototype,child.WeakMap.prototype].map(proto=>({proto,get:proto.get,set:proto.set}));
        const assigns=[Object,child.Object].map(object=>({object,assign:object.assign}));
        let calls=0, failure=null, result=null;
        for (const saved of methods) {
            saved.proto.get=function(key){calls++;return Reflect.apply(saved.get,this,[key]);};
            saved.proto.set=function(key,value){calls++;return Reflect.apply(saved.set,this,[key,value]);};
        }
        for (const saved of assigns) saved.object.assign=function(...args){calls++;return Reflect.apply(saved.assign,this,args);};
        try {
            const api=WebGLRenderingContext.prototype;
            const buffer=api.createBuffer.call(childGL);
            api.bindBuffer.call(childGL,childGL.ARRAY_BUFFER,buffer);
            api.bufferData.call(childGL,childGL.ARRAY_BUFFER,new Uint8Array([1,2,3,4]),childGL.STATIC_DRAW);
            api.clearColor.call(childGL,1,0,0,1);api.clear.call(childGL,childGL.COLOR_BUFFER_BIT);
            const pixel=new Uint8Array(4);api.readPixels.call(childGL,0,0,1,1,childGL.RGBA,childGL.UNSIGNED_BYTE,pixel);
            result=[api.getBufferParameter.call(childGL,childGL.ARRAY_BUFFER,childGL.BUFFER_SIZE),Array.from(pixel),api.getError.call(childGL)];
        } catch(e) { failure=e.name+': '+e.message; }
        finally {
            for(const saved of methods){saved.proto.get=saved.get;saved.proto.set=saved.set;}
            for(const saved of assigns)saved.object.assign=saved.assign;
        }
        return {calls,failure,result};
    })()"#).unwrap(), json!({"calls":0,"failure":null,"result":[4,[255,0,0,255],0]}));
}

#[tokio::test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
async fn borrowed_retired_frame_context_stays_lost_without_mutating_parent() {
    let mut runtime = runtime();
    runtime.evaluate(r#"(() => {
        globalThis.parentGL=document.getElementById('canvas').getContext('webgl',{preserveDrawingBuffer:true});
        parentGL.clearColor(0,1,0,1);parentGL.clear(parentGL.COLOR_BUFFER_BIT);
    })()"#).unwrap();
    let frame=obscura_js::frame::FrameRealm::new(&mut runtime,77,0,"http://example.com/frame",
        "<html><body><canvas id='canvas' width='2' height='2'></canvas></body></html>").unwrap();
    assert_eq!(frame.evaluate(&mut runtime,r#"(() => {
        globalThis.childCanvas=document.getElementById('canvas');
        globalThis.childGL=childCanvas.getContext('webgl',{preserveDrawingBuffer:true});
        return !!childGL;
    })()"#).unwrap(),json!(true));
    runtime.evaluate(r#"(() => {
        globalThis.retainedGL=__obscura_frameObjects[77].window.childGL;
        globalThis.retainedCanvas=__obscura_frameObjects[77].window.childCanvas;
    })()"#).unwrap();
    drop(frame);
    runtime.collect_garbage();
    assert_eq!(runtime.evaluate(r#"(() => {
        const api=WebGLRenderingContext.prototype;
        const getter=Object.getOwnPropertyDescriptor(api,'canvas').get;
        api.clearColor.call(retainedGL,1,0,0,1);api.clear.call(retainedGL,retainedGL.COLOR_BUFFER_BIT);
        const pixel=new Uint8Array(4);parentGL.readPixels(0,0,1,1,parentGL.RGBA,parentGL.UNSIGNED_BYTE,pixel);
        return [getter.call(retainedGL)===retainedCanvas,api.isContextLost.call(retainedGL),
            api.getError.call(retainedGL),api.getError.call(retainedGL),Array.from(pixel),parentGL.getError()];
    })()"#).unwrap(),json!([true,true,0x9242,0,[0,255,0,255],0]));
    runtime.run_event_loop_bounded(20).await.unwrap();
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn read_pixels_uses_cross_realm_view_internal_slots_without_author_hooks() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{const frame=document.createElement('iframe');document.body.appendChild(frame);const w=frame.contentWindow,gl=document.createElement('canvas').getContext('webgl',{preserveDrawingBuffer:true});gl.clearColor(1,0,0,1);gl.clear(gl.COLOR_BUFFER_BIT);const result={};for(const kind of ['Uint8Array','Uint8ClampedArray','DataView','Uint16Array','Proxy','forged','shadowedUint8']){const backing=new w.ArrayBuffer(8);const bytes=new Uint8Array(backing);bytes.fill(165);let traps=0,view;if(kind==='Proxy')view=new Proxy(new w.Uint8Array(backing,2,4),{});else if(kind==='forged')view={get byteLength(){traps++;return 4},get buffer(){traps++;return backing},set(){traps++},[Symbol.toStringTag]:'Uint8Array'};else if(kind==='shadowedUint8'){view=new w.Uint8Array(backing,2,4);for(const name of['buffer','byteLength','byteOffset','length'])Object.defineProperty(view,name,{get(){traps++;throw Error('author '+name)}});view.set=()=>{traps++;throw Error('author set')};}else view=kind==='DataView'?new w.DataView(backing,2,4):kind==='Uint16Array'?new w.Uint16Array(backing,2,2):new w[kind](backing,2,4);let error=null;try{gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,view)}catch(e){error=e.name}result[kind]={exception:error,error:gl.getError(),bytes:Array.from(bytes),traps};}frame.remove();return result})()"#).unwrap(), serde_json::from_str::<serde_json::Value>(r#"{"Uint8Array":{"exception":null,"error":0,"bytes":[165,165,255,0,0,255,165,165],"traps":0},"Uint8ClampedArray":{"exception":null,"error":0,"bytes":[165,165,255,0,0,255,165,165],"traps":0},"DataView":{"exception":null,"error":1282,"bytes":[165,165,165,165,165,165,165,165],"traps":0},"Uint16Array":{"exception":null,"error":1282,"bytes":[165,165,165,165,165,165,165,165],"traps":0},"Proxy":{"exception":"TypeError","error":0,"bytes":[165,165,165,165,165,165,165,165],"traps":0},"forged":{"exception":"TypeError","error":0,"bytes":[165,165,165,165,165,165,165,165],"traps":0},"shadowedUint8":{"exception":null,"error":0,"bytes":[165,165,255,0,0,255,165,165],"traps":0}}"#).unwrap());
}

#[test]
#[ignore = "requires OBSCURA_WEBGL_ENABLE=1, helper and runtime"]
fn webgl_private_records_do_not_invoke_inherited_object_setters() {
    let mut runtime = runtime();
    assert_eq!(runtime.evaluate(r#"(()=>{
    const canvas=document.getElementById('canvas')||document.createElement('canvas');
    canvas.width=canvas.height=2;
    const keys=['object','size','maxAttributes','next','Buffer'];
    const saved=keys.map(key=>[key,Object.getOwnPropertyDescriptor(Object.prototype,key)]);
    const calls={object:0,size:0,maxAttributes:0,next:0,Buffer:0};
    let result=null,failure=null;
    try {
        for(const key of keys)Object.defineProperty(Object.prototype,key,{configurable:true,set(value){
            calls[key]++;
            Object.defineProperty(this,key,{value,writable:true,enumerable:true,configurable:true});
        }});
        const gl=canvas.getContext('webgl',{preserveDrawingBuffer:true});
        const buffer=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,buffer);
        gl.bufferData(gl.ARRAY_BUFFER,new Uint8Array([1,2,3,4]),gl.STATIC_DRAW);
        gl.bufferSubData(gl.ARRAY_BUFFER,1,new Uint8Array([9,8]));
        gl.clearColor(1,0,0,1);gl.clear(gl.COLOR_BUFFER_BIT);
        const pixel=new Uint8Array(4);gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
        result=[gl.getBufferParameter(gl.ARRAY_BUFFER,gl.BUFFER_SIZE),Array.from(pixel),
            gl.getParameter(gl.ARRAY_BUFFER_BINDING)===buffer,gl.getError()];
    }catch(e){failure=e.name+': '+e.message;}
    finally{for(const[key,descriptor]of saved){if(descriptor)Object.defineProperty(Object.prototype,key,descriptor);else delete Object.prototype[key];}}
    return{calls,failure,result};
})()"#).unwrap(), json!({
        "calls":{"object":0,"size":0,"maxAttributes":0,"next":0,"Buffer":0},
        "failure":null,"result":[4,[255,0,0,255],true,0]
    }));
}
