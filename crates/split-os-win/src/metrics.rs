use split_core::SplitError;
use windows::Win32::Foundation::NO_ERROR;
use windows::Win32::NetworkManagement::IpHelper::{
    GetIpInterfaceEntry, SetIpInterfaceEntry, MIB_IPINTERFACE_ROW,
};
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::Win32::Networking::WinSock::AF_INET;

#[derive(Debug, Clone, Copy)]
pub struct InterfaceMetricState {
    pub metric: u32,
    pub automatic_metric: bool,
}

pub fn get_ipv4_interface_metric(interface_luid: u64) -> Result<InterfaceMetricState, SplitError> {
    let mut row = MIB_IPINTERFACE_ROW::default();
    row.Family = AF_INET;
    row.InterfaceLuid = NET_LUID_LH {
        Value: interface_luid,
    };

    let ret = unsafe { GetIpInterfaceEntry(&mut row) };
    if ret != NO_ERROR {
        return Err(SplitError::Os(format!(
            "读取网卡跃点数失败：错误码 {}",
            ret.0
        )));
    }

    Ok(InterfaceMetricState {
        metric: row.Metric,
        automatic_metric: row.UseAutomaticMetric.into(),
    })
}

/// Sets IPv4 interface metric in ActiveStore via `SetIpInterfaceEntry`.
/// NOTE: `row.SitePrefixLength` MUST be zeroed for `AF_INET` before calling `SetIpInterfaceEntry`,
/// otherwise Windows returns `ERROR_INVALID_PARAMETER` (87).
pub fn set_ipv4_interface_metric(
    interface_luid: u64,
    automatic: bool,
    metric: u32,
) -> Result<(), SplitError> {
    let mut row = MIB_IPINTERFACE_ROW::default();
    row.Family = AF_INET;
    row.InterfaceLuid = NET_LUID_LH {
        Value: interface_luid,
    };

    let ret = unsafe { GetIpInterfaceEntry(&mut row) };
    if ret != NO_ERROR {
        return Err(SplitError::Os(format!(
            "读取网卡接口配置失败：错误码 {}",
            ret.0
        )));
    }

    // Critical Win32 requirement for IPv4 SetIpInterfaceEntry.
    row.SitePrefixLength = 0;
    row.UseAutomaticMetric = automatic.into();
    row.Metric = if automatic { 0 } else { metric };

    let ret = unsafe { SetIpInterfaceEntry(&mut row) };
    if ret != NO_ERROR {
        return Err(SplitError::Os(format!(
            "设置网卡跃点数失败：错误码 {}",
            ret.0
        )));
    }
    Ok(())
}
