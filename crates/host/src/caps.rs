//! `podstage-host caps`. What the GPU can encode: one host-v3
//! `Capabilities` line on stdout, the probe's diagnostics on stderr. The
//! head advertises exactly these codecs; a codec it advertises but no
//! session encodes fails the stream after Moonlight chose it.

use moonshine::gpu::GpuContext;
use moonshine::healthcheck::probe_capabilities;
use podstage_proto::host::Capabilities;

/// `caps`: prints the capabilities and exits 0, also when the GPU encodes
/// nothing (`codecs` 0): a missing encoder is a finding, not a failure.
pub fn run(args: &[String]) -> Result<(), String> {
    if !args.is_empty() {
        return Err("usage: podstage-host caps".into());
    }
    let caps = probe();
    let line = serde_json::to_string(&caps).map_err(|e| format!("caps: {e}"))?;
    println!("{line}");
    Ok(())
}

/// The GPU's Vulkan Video encode capabilities. Without an encode queue, or
/// without DMA-BUF import (a session cannot hand its frames to the
/// encoder), no codec and no HDR.
pub fn probe() -> Capabilities {
    let probed = probe_capabilities(None, &GpuContext::new());
    if !probed.dma_buf_supported && probed.supported_codecs != 0 {
        tracing::warn!("the GPU encodes but imports no DMA-BUF: no codec is offered");
    }
    let codecs = if probed.dma_buf_supported {
        probed.supported_codecs
    } else {
        0
    };
    Capabilities {
        codecs,
        hdr: codecs != 0 && probed.hdr_supported,
        pyrowave: probed.pyrowave_supported,
        fps_millihz: true,
        own_guide: true,
        sealed: true,
        beside: false,
    }
}
