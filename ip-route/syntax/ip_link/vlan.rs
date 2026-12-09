use super::group;

group! {
    const TYPE_VLAN;
    ~ repeat: star,
    ~ init => {
        use rt_link::{VlanFlags, IflaVlanFlags, VlanProtocols, IflaVlanQosMapping};

        let mut vlan = attrs
            .nested_linkinfo()
            .nested_data_vlan();
        let mut flags = IflaVlanFlags::new();
        let mut set_flag = |f: VlanFlags, val: bool| {
            flags.mask |= f as u32;
            if val {
                flags.flags |= f as u32;
            } else {
                flags.flags &= !(f as u32);
            }
        };
    }
    ~ fini => {
        if flags != Default::default() {
            vlan = vlan.push_flags(flags);
        }
        attrs = vlan
            .end_nested()
            .end_nested();
    }
    "protocol", "802.1ad" => {
        vlan = vlan.push_protocol(VlanProtocols::_8021ad as u16);
    }
    "protocol", "802.1Q" => {
        vlan = vlan.push_protocol(VlanProtocols::_8021q as u16);
    }
    "id", val: u16 => {
        vlan = vlan.push_id(val);
    }
    "reorder_hdr", val: bool => {
        set_flag(VlanFlags::ReorderHdr, val);
    }
    "gvrp", val: bool => {
        set_flag(VlanFlags::Gvrp, val);
    }
    "mvrp", val: bool => {
        set_flag(VlanFlags::Mvrp, val);
    }
    "loose_binding", val: bool => {
        set_flag(VlanFlags::LooseBinding, val);
    }
    "bridge_binding", val: bool => {
        set_flag(VlanFlags::BridgeBinding, val);
    }
    "ingress-qos-map", &INGRESS_QOS_MAP => {}
    "egress-qos-map", &EGRESS_QOS_MAP => {}
}

group! {
    const INGRESS_QOS_MAP;
    ~ init => { let mut qos_map = vlan.nested_ingress_qos(); }
    ~ fini => { vlan = qos_map.end_nested(); }
    &QOS_MAP => {}
}

group! {
    const EGRESS_QOS_MAP;
    ~ init => { let mut qos_map = vlan.nested_egress_qos(); }
    ~ fini => { vlan = qos_map.end_nested(); }
    &QOS_MAP => {}
}

group! {
    const QOS_MAP;
    ~ repeat: plus,
    v: (u32, u32) as "format:{}:{}" => {
        qos_map = qos_map.push_mapping(IflaVlanQosMapping {
            from: v.0,
            to: v.1,
        });
    }
}
