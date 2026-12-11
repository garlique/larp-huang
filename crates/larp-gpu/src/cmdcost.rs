//! What a single GPU command costs, measured.
//!
//! The visibility-4 frame is ~10,000 indirect commands a frame at ~5.3 µs of
//! graphics-queue time each (`LARP_DRAW_STAT` and `LARP_CARD_TIMES` windows,
//! r²=0.79 over a 32× range of command counts), while resolution barely matters
//! (a DLSS step buys ~3 fps) and depth rejection is closed off by the title's own
//! `ALWAYS` depth function on those passes. That cost model has one term left that
//! we can act on: the price of issuing a command. So this measures it, on whatever
//! GPU the machine has, with no game and no capture tool in the loop.
//!
//! The four variants ask the same trivial work (a degenerate triangle, no
//! descriptors, no textures) at the same total record count, differing only in how
//! the commands are grouped:
//!
//! - `indirect_1`: one `ExecuteIndirect` per record - what the title does today.
//! - `indirect_k`: K records per `ExecuteIndirect`, from one contiguous buffer.
//! - `direct_1`: one `DrawInstanced` per record.
//! - `direct_k`: K instances per `DrawInstanced`.
//!
//! If the curve is per-command dominated (`indirect_1` costs several times
//! `indirect_k`), gathering records per pipeline is worth milliseconds and the
//! batching work is justified by arithmetic. If the two coincide, the cost is
//! per-record, nothing in a translation layer can group it away, and that is said
//! with a measurement behind it rather than another theory.
//!
//! Run it from the repository root:
//!
//! ```text
//! cargo test --release -p larp-gpu --lib -- --ignored --nocapture cmdcost
//! ```
//!
//! It is `#[ignore]`d because it needs a D3D12 device and takes a few seconds; a
//! machine with no device reports that and passes.
#![allow(dead_code)]

/// Bytes of one `DrawInstanced` indirect record.
const RECORD: usize = 16;
/// Records each variant runs in total.
const RECORDS: u32 = 262_144;
/// Records per command in the grouped variants.
const GROUP: u32 = 8;

/// The work: a triangle that resolves to nothing, so the queue time is command
/// handling and not shading.
const VS: &str = r#"
struct VOut { float4 p : SV_Position; };
VOut main(uint id : SV_VertexID) {
    VOut o;
    // Degenerate: all three vertices at the same clip-space point.
    o.p = float4(0.0, 0.0, 0.0, 1.0);
    return o;
}
"#;

const PS: &str = r#"
float4 main(float4 p : SV_Position) : SV_Target { return float4(0.0, 0.0, 0.0, 1.0); }
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::ManuallyDrop;
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D_FEATURE_LEVEL_12_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::core::*;

    /// Names the step that failed: E_INVALIDARG from a D3D12 call is meaningless
    /// without saying which one.

    /// Any corruption/error messages the debug layer stored, printed. Silent when
    /// the layer is not installed, which the start line already says.
    unsafe fn dump_info_queue(device: &ID3D12Device, what: &str) {
        // SAFETY: the caller's device; every call below is a COM query on it.
        unsafe {
        let Ok(iq) = device.cast::<ID3D12InfoQueue>() else { return };
        let n = iq.GetNumStoredMessages();
        for i in n.saturating_sub(6)..n {
            let mut size = 0usize;
            if iq.GetMessage(i, None, &mut size).is_err() {
                continue;
            }
            let mut buf = vec![0u8; size.max(core::mem::size_of::<D3D12_MESSAGE>())];
            let ok = iq
                .GetMessage(i, Some(buf.as_mut_ptr().cast::<D3D12_MESSAGE>()), &mut size)
                .is_ok();
            if !ok {
                continue;
            }
            // SAFETY: the API filled the struct at the front of the buffer.
            let msg = unsafe { &*(buf.as_ptr() as *const D3D12_MESSAGE) };
            if (msg.Severity.0 as u32) > 1 {
                continue; // CORRUPTION(0) and ERROR(1) only
            }
            let desc =
                unsafe { std::slice::from_raw_parts(msg.pDescription as *const u8, msg.DescriptionByteLength) };
            println!("  debug layer, at {what}: {}", String::from_utf8_lossy(desc));
        }
        }
    }

    fn m<T>(r: windows::core::Result<T>, what: &str) -> T {
        r.unwrap_or_else(|e| panic!("{what}: {e}"))
    }

    fn byte_code(bytes: &[u8]) -> D3D12_SHADER_BYTECODE {
        D3D12_SHADER_BYTECODE {
            pShaderBytecode: bytes.as_ptr().cast(),
            BytecodeLength: bytes.len(),
        }
    }

    fn buffer_desc(len: u64) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: len,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        }
    }

    fn heap(t: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
        D3D12_HEAP_PROPERTIES {
            Type: t,
            ..Default::default()
        }
    }

    /// The curve: µs per command and per record, for the same total work issued
    /// one-record-per-command and group-per-command.
    #[test]
    #[ignore = "needs a D3D12 device; run with --ignored --nocapture"]
    fn command_cost_curve() {
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            if D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).is_err() {
                println!("cmdcost: no D3D12 device on this machine; nothing measured");
                return;
            }
            let device = device.expect("a device");

            // The debug layer plus the info queue: E_INVALIDARG from a D3D12 call
            // is otherwise unreadable, and guessing at it has already cost enough.
            // Opt-in: on this machine enabling the layer removed the device at the
            // first driver call, so it is off unless CMDCOST_DEBUG asks for it.
            let debug = std::env::var_os("CMDCOST_DEBUG").is_some();
            if debug {
                let mut dbg: Option<ID3D12Debug> = None;
                if D3D12GetDebugInterface(&mut dbg).is_ok() {
                    let _ = dbg.expect("the debug interface").EnableDebugLayer();
                }
            }
            println!("cmdcost: D3D12 debug layer: {}", if debug { "on" } else { "unavailable" });

            let vs = crate::host::compile(VS, s!("main"), s!("vs_5_0")).expect("vs");
            let ps = crate::host::compile(PS, s!("main"), s!("ps_5_0")).expect("ps");

            let mut rs_blob: Option<ID3DBlob> = None;
            D3D12SerializeRootSignature(
                &D3D12_ROOT_SIGNATURE_DESC {
                    Flags: D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
                    ..Default::default()
                },
                D3D_ROOT_SIGNATURE_VERSION_1,
                &mut rs_blob,
                None,
            )
            .expect("serialize root signature");
            let rs_blob = rs_blob.expect("a blob");
            let root: ID3D12RootSignature = device
                .CreateRootSignature(
                    0,
                    std::slice::from_raw_parts(rs_blob.GetBufferPointer().cast::<u8>(), rs_blob.GetBufferSize()),
                )
                .expect("root signature");

            let rtv_heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                })
                .expect("rtv heap");
            let cpu_rtv = rtv_heap.GetCPUDescriptorHandleForHeapStart();

            let mut rt: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &heap(D3D12_HEAP_TYPE_DEFAULT),
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Alignment: 0,
                        Width: 2560,
                        Height: 1440,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    },
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    None,
                    &mut rt,
                )
                .expect("render target");
            let rt = rt.expect("a render target");
            device.CreateRenderTargetView(&rt, None, cpu_rtv);

            let mut pso_desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: ManuallyDrop::new(Some(root.clone())),
                VS: byte_code(&vs),
                PS: byte_code(&ps),
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                // SampleMask 0 (the struct default) is invalid with a 1-sample
                // target - the layer's own full-screen PSO spells this out.
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                ..Default::default()
            };
            pso_desc.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
            pso_desc.BlendState.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let pso: ID3D12PipelineState = device.CreateGraphicsPipelineState(&pso_desc).expect("pso");

            let mut args: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &heap(D3D12_HEAP_TYPE_UPLOAD),
                    D3D12_HEAP_FLAG_NONE,
                    &buffer_desc(RECORDS as u64 * RECORD as u64),
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                    None,
                    &mut args,
                )
                .expect("argument buffer");
            let args = args.expect("arguments");
            {
                let mut p: *mut std::ffi::c_void = std::ptr::null_mut();
                args.Map(0, None, Some(&mut p)).expect("map arguments");
                let records = std::slice::from_raw_parts_mut(p.cast::<D3D12_DRAW_ARGUMENTS>(), RECORDS as usize);
                for r in records.iter_mut() {
                    r.VertexCountPerInstance = 3;
                    r.InstanceCount = 1;
                }
            }

            let mut arg_desc = [D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE_DRAW,
                ..Default::default()
            }];
            let mut sig: Option<ID3D12CommandSignature> = None;
            device
                .CreateCommandSignature(
                    &D3D12_COMMAND_SIGNATURE_DESC {
                        ByteStride: RECORD as u32,
                        NumArgumentDescs: 1,
                        pArgumentDescs: arg_desc.as_ptr(),
                        ..Default::default()
                    },
                    None,
                    &mut sig,
                )
                .expect("command signature");
            let sig = sig.expect("a signature");

            let cq: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("queue");


            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("allocator");
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, Some(&pso))
                .expect("command list");
            // A fresh list is already recording; the loop resets it, so close it
            // once here.
            list.Close().expect("close the fresh list");
            let fence: ID3D12Fence = device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .expect("fence");

            let vp = D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: 2560.0,
                Height: 1440.0,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };

            println!("cmdcost: {RECORDS} records, group {GROUP}, degenerate triangles, 2560x1440 target, {}", adapter_name());
            let record = |label: &str, commands: u32, indirect: bool| -> Result<()> {
                let per = RECORDS / commands;
                let mut best = f64::MAX;
                let mut pass = fence.GetCompletedValue();
                // Three passes, the quickest kept: the first warms the driver.
                for _ in 0..3 {
                    m(allocator.Reset(), "allocator.Reset");
                    m(list.Reset(&allocator, Some(&pso)), "list.Reset");
                    list.SetGraphicsRootSignature(&root);
                    list.SetPipelineState(&pso);
                    // Not baked into the PSO: drawing without a topology set is
                    // E_INVALIDARG.
                    list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                    list.RSSetViewports(&[vp]);
                    list.OMSetRenderTargets(1, Some(&cpu_rtv), false, None);
                    if indirect {
                        for c in 0..commands {
                            list.ExecuteIndirect(
                                &sig,
                                per,
                                &args,
                                c as u64 * per as u64 * RECORD as u64,
                                None::<&ID3D12Resource>,
                                0,
                            );
                        }
                    } else {
                        for _ in 0..commands {
                            list.DrawInstanced(3, per, 0, 0);
                        }
                    }
                    if let Err(e) = list.Close() {
                        dump_info_queue(&device, "list.Close");
                        panic!("list.Close: {e}");
                    }
                    let base: ID3D12CommandList = m(list.clone().cast::<ID3D12CommandList>(), "cast to command list");
                    // Completion timing: a fresh fence value per pass, so the wait
                    // is for this pass's work and not for something already done.
                    pass += 1;
                    let wait = CreateEventW(None, false, false, None)?;
                    m(fence.SetEventOnCompletion(pass, wait), "SetEventOnCompletion");
                    let began = std::time::Instant::now();
                    cq.ExecuteCommandLists(&[Some(base)]);
                    m(cq.Signal(&fence, pass), "queue Signal");
                    WaitForSingleObject(wait, 60_000);
                    let _ = CloseHandle(wait);
                    best = best.min(began.elapsed().as_secs_f64() * 1e3);
                }
                let ms = best;
                println!(
                    "  {label:12} {:6} commands {:8.2} ms  {:7.2} us/command  {:7.3} us/record",
                    commands,
                    ms,
                    ms * 1e3 / commands as f64,
                    ms * 1e3 / RECORDS as f64
                );
                Ok(())
            };

            // Direct first: if this fails too the problem is the harness, not the
            // command signature, and the message says which.
            record("direct_1", RECORDS, false).expect("direct_1");
            record("indirect_1", RECORDS, true).expect("indirect_1");
            record(&format!("indirect_{GROUP}"), RECORDS / GROUP, true).expect("indirect_k");
            record(&format!("direct_{GROUP}"), RECORDS / GROUP, false).expect("direct_k");
        }
    }

    fn adapter_name() -> String {
        use windows::Win32::Graphics::Dxgi::*;
        unsafe {
            let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
                return "unknown GPU".to_owned();
            };
            let Ok(adapter) = factory.EnumAdapters1(0) else {
                return "unknown GPU".to_owned();
            };
            let Ok(desc) = adapter.GetDesc1() else { return "unknown GPU".to_owned() };
            let w: Vec<u16> = desc.Description.iter().copied().take_while(|&c| c != 0).collect();
            format!("on {}", String::from_utf16_lossy(&w))
        }
    }
}
