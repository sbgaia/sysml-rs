// Relationship and scalar properties by metaclass.
//! Relationship queries grouped by declaring metaclass.
//! Singular queries return None for an absent link. Missing information
//! needed to compute a derived value can yield Error::Pending.
use crate::{batch::{Batch, properties::READS}, Handle, Result};

pub mod accept_action_usage {
    use super::*;
    pub fn payload_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[0].single(model, receiver)
    }
    pub fn payload_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[1].single(model, receiver)
    }
    pub fn receiver_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[2].single(model, receiver)
    }
}

pub mod action_definition {
    use super::*;
    pub fn action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[3].read(model, receiver)
    }
}

pub mod action_usage {
    use super::*;
    pub fn action_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[4].read(model, receiver)
    }
}

pub mod actor_membership {
    use super::*;
    pub fn owned_actor_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[5].single(model, receiver)
    }
}

pub mod allocation_definition {
    use super::*;
    pub fn allocation(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[6].read(model, receiver)
    }
}

pub mod allocation_usage {
    use super::*;
    pub fn allocation_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[7].read(model, receiver)
    }
}

pub mod analysis_case_definition {
    use super::*;
    pub fn result_expression(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[8].single(model, receiver)
    }
}

pub mod analysis_case_usage {
    use super::*;
    pub fn analysis_case_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[9].single(model, receiver)
    }
    pub fn result_expression(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[10].single(model, receiver)
    }
}

pub mod annotating_element {
    use super::*;
    pub fn annotated_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[11].read(model, receiver)
    }
    pub fn annotation(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[12].read(model, receiver)
    }
    pub fn owned_annotating_relationship(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[13].read(model, receiver)
    }
    pub fn owning_annotating_relationship(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[14].single(model, receiver)
    }
}

pub mod annotation {
    use super::*;
    pub fn annotated_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[15].single(model, receiver)
    }
    pub fn annotating_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[16].single(model, receiver)
    }
    pub fn owned_annotating_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[17].single(model, receiver)
    }
    pub fn owning_annotated_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[18].single(model, receiver)
    }
    pub fn owning_annotating_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[19].single(model, receiver)
    }
}

pub mod assert_constraint_usage {
    use super::*;
    pub fn asserted_constraint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[20].single(model, receiver)
    }
}

pub mod assignment_action_usage {
    use super::*;
    pub fn referent(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[21].single(model, receiver)
    }
    pub fn target_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[22].single(model, receiver)
    }
    pub fn value_expression(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[23].single(model, receiver)
    }
}

pub mod association {
    use super::*;
    pub fn association_end(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[24].read(model, receiver)
    }
    pub fn related_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[25].read(model, receiver)
    }
    pub fn source_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[26].single(model, receiver)
    }
    pub fn target_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[27].read(model, receiver)
    }
}

pub mod attribute_usage {
    use super::*;
    pub fn attribute_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[28].read(model, receiver)
    }
}

pub mod behavior {
    use super::*;
    pub fn parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[29].read(model, receiver)
    }
    pub fn step(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[30].read(model, receiver)
    }
}

pub mod boolean_expression {
    use super::*;
    pub fn predicate(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[31].single(model, receiver)
    }
}

pub mod calculation_definition {
    use super::*;
    pub fn calculation(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[32].read(model, receiver)
    }
}

pub mod calculation_usage {
    use super::*;
    pub fn calculation_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[33].single(model, receiver)
    }
}

pub mod case_definition {
    use super::*;
    pub fn actor_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[34].read(model, receiver)
    }
    pub fn objective_requirement(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[35].single(model, receiver)
    }
    pub fn subject_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[36].single(model, receiver)
    }
}

pub mod case_usage {
    use super::*;
    pub fn actor_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[37].read(model, receiver)
    }
    pub fn case_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[38].single(model, receiver)
    }
    pub fn objective_requirement(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[39].single(model, receiver)
    }
    pub fn subject_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[40].single(model, receiver)
    }
}

pub mod classifier {
    use super::*;
    pub fn owned_subclassification(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[41].read(model, receiver)
    }
}

pub mod concern_usage {
    use super::*;
    pub fn concern_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[42].single(model, receiver)
    }
}

pub mod conjugated_port_definition {
    use super::*;
    pub fn original_port_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[43].single(model, receiver)
    }
    pub fn owned_port_conjugator(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[44].single(model, receiver)
    }
}

pub mod conjugated_port_typing {
    use super::*;
    pub fn conjugated_port_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[45].single(model, receiver)
    }
    pub fn port_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[46].single(model, receiver)
    }
}

pub mod conjugation {
    use super::*;
    pub fn conjugated_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[47].single(model, receiver)
    }
    pub fn original_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[48].single(model, receiver)
    }
    pub fn owning_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[49].single(model, receiver)
    }
}

pub mod connection_definition {
    use super::*;
    pub fn connection_end(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[50].read(model, receiver)
    }
}

pub mod connection_usage {
    use super::*;
    pub fn connection_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[51].read(model, receiver)
    }
}

pub mod connector {
    use super::*;
    pub fn association(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[52].read(model, receiver)
    }
    pub fn connector_end(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[53].read(model, receiver)
    }
    pub fn default_featuring_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[54].single(model, receiver)
    }
    pub fn related_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[55].read(model, receiver)
    }
    pub fn source_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[56].single(model, receiver)
    }
    pub fn target_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[57].read(model, receiver)
    }
}

pub mod constraint_usage {
    use super::*;
    pub fn constraint_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[58].single(model, receiver)
    }
}

pub mod cross_subsetting {
    use super::*;
    pub fn crossed_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[59].single(model, receiver)
    }
    pub fn crossing_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[60].single(model, receiver)
    }
}

pub mod definition {
    use super::*;
    pub fn directed_usage(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[61].read(model, receiver)
    }
    pub fn owned_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[62].read(model, receiver)
    }
    pub fn owned_allocation(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[63].read(model, receiver)
    }
    pub fn owned_analysis_case(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[64].read(model, receiver)
    }
    pub fn owned_attribute(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[65].read(model, receiver)
    }
    pub fn owned_calculation(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[66].read(model, receiver)
    }
    pub fn owned_case(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[67].read(model, receiver)
    }
    pub fn owned_concern(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[68].read(model, receiver)
    }
    pub fn owned_connection(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[69].read(model, receiver)
    }
    pub fn owned_constraint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[70].read(model, receiver)
    }
    pub fn owned_enumeration(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[71].read(model, receiver)
    }
    pub fn owned_flow(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[72].read(model, receiver)
    }
    pub fn owned_interface(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[73].read(model, receiver)
    }
    pub fn owned_item(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[74].read(model, receiver)
    }
    pub fn owned_metadata(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[75].read(model, receiver)
    }
    pub fn owned_occurrence(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[76].read(model, receiver)
    }
    pub fn owned_part(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[77].read(model, receiver)
    }
    pub fn owned_port(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[78].read(model, receiver)
    }
    pub fn owned_reference(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[79].read(model, receiver)
    }
    pub fn owned_rendering(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[80].read(model, receiver)
    }
    pub fn owned_requirement(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[81].read(model, receiver)
    }
    pub fn owned_state(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[82].read(model, receiver)
    }
    pub fn owned_transition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[83].read(model, receiver)
    }
    pub fn owned_usage(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[84].read(model, receiver)
    }
    pub fn owned_use_case(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[85].read(model, receiver)
    }
    pub fn owned_verification_case(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[86].read(model, receiver)
    }
    pub fn owned_view(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[87].read(model, receiver)
    }
    pub fn owned_viewpoint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[88].read(model, receiver)
    }
    pub fn usage(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[89].read(model, receiver)
    }
    pub fn variant(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[90].read(model, receiver)
    }
    pub fn variant_membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[91].read(model, receiver)
    }
}

pub mod dependency {
    use super::*;
    pub fn client(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[92].read(model, receiver)
    }
    pub fn supplier(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[93].read(model, receiver)
    }
}

pub mod differencing {
    use super::*;
    pub fn differencing_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[94].single(model, receiver)
    }
    pub fn type_differenced(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[95].single(model, receiver)
    }
}

pub mod disjoining {
    use super::*;
    pub fn disjoining_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[96].single(model, receiver)
    }
    pub fn owning_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[97].single(model, receiver)
    }
    pub fn type_disjoined(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[98].single(model, receiver)
    }
}

pub mod documentation {
    use super::*;
    pub fn documented_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[99].single(model, receiver)
    }
}

pub mod element {
    use super::*;
    pub fn documentation(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[100].read(model, receiver)
    }
    pub fn owned_annotation(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[101].read(model, receiver)
    }
    pub fn owned_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[102].read(model, receiver)
    }
    pub fn owned_relationship(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[103].read(model, receiver)
    }
    pub fn owner(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[104].single(model, receiver)
    }
    pub fn owning_membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[105].single(model, receiver)
    }
    pub fn owning_namespace(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[106].single(model, receiver)
    }
    pub fn owning_relationship(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[107].single(model, receiver)
    }
    pub fn textual_representation(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[108].read(model, receiver)
    }
}

pub mod element_filter_membership {
    use super::*;
    pub fn condition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[109].single(model, receiver)
    }
}

pub mod enumeration_definition {
    use super::*;
    pub fn enumerated_value(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[110].read(model, receiver)
    }
}

pub mod enumeration_usage {
    use super::*;
    pub fn enumeration_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[111].single(model, receiver)
    }
}

pub mod event_occurrence_usage {
    use super::*;
    pub fn event_occurrence(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[112].single(model, receiver)
    }
}

pub mod exhibit_state_usage {
    use super::*;
    pub fn exhibited_state(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[113].single(model, receiver)
    }
}

pub mod expression {
    use super::*;
    pub fn function(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[114].single(model, receiver)
    }
    pub fn result(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[115].single(model, receiver)
    }
}

pub mod feature {
    use super::*;
    pub fn chaining_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[116].read(model, receiver)
    }
    pub fn cross_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[117].single(model, receiver)
    }
    pub fn end_owning_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[118].single(model, receiver)
    }
    pub fn feature_target(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[119].single(model, receiver)
    }
    pub fn featuring_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[120].read(model, receiver)
    }
    pub fn owned_cross_subsetting(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[121].single(model, receiver)
    }
    pub fn owned_feature_chaining(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[122].read(model, receiver)
    }
    pub fn owned_feature_inverting(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[123].read(model, receiver)
    }
    pub fn owned_redefinition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[124].read(model, receiver)
    }
    pub fn owned_reference_subsetting(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[125].single(model, receiver)
    }
    pub fn owned_subsetting(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[126].read(model, receiver)
    }
    pub fn owned_type_featuring(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[127].read(model, receiver)
    }
    pub fn owned_typing(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[128].read(model, receiver)
    }
    pub fn owning_feature_membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[129].single(model, receiver)
    }
    pub fn owning_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[130].single(model, receiver)
    }
    pub fn r#type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[131].read(model, receiver)
    }
}

pub mod feature_chain_expression {
    use super::*;
    pub fn target_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[132].single(model, receiver)
    }
}

pub mod feature_chaining {
    use super::*;
    pub fn chaining_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[133].single(model, receiver)
    }
    pub fn feature_chained(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[134].single(model, receiver)
    }
}

pub mod feature_inverting {
    use super::*;
    pub fn feature_inverted(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[135].single(model, receiver)
    }
    pub fn inverting_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[136].single(model, receiver)
    }
    pub fn owning_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[137].single(model, receiver)
    }
}

pub mod feature_membership {
    use super::*;
    pub fn owned_member_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[138].single(model, receiver)
    }
    pub fn owning_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[139].single(model, receiver)
    }
}

pub mod feature_reference_expression {
    use super::*;
    pub fn referent(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[140].single(model, receiver)
    }
}

pub mod feature_typing {
    use super::*;
    pub fn owning_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[141].single(model, receiver)
    }
    pub fn r#type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[142].single(model, receiver)
    }
    pub fn typed_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[143].single(model, receiver)
    }
}

pub mod feature_value {
    use super::*;
    pub fn feature_with_value(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[144].single(model, receiver)
    }
    pub fn value(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[145].single(model, receiver)
    }
}

pub mod flow {
    use super::*;
    pub fn flow_end(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[146].read(model, receiver)
    }
    pub fn interaction(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[147].read(model, receiver)
    }
    pub fn payload_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[148].single(model, receiver)
    }
    pub fn payload_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[149].read(model, receiver)
    }
    pub fn source_output_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[150].single(model, receiver)
    }
    pub fn target_input_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[151].single(model, receiver)
    }
}

pub mod flow_definition {
    use super::*;
    pub fn flow_end(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[152].read(model, receiver)
    }
}

pub mod flow_usage {
    use super::*;
    pub fn flow_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[153].read(model, receiver)
    }
}

pub mod for_loop_action_usage {
    use super::*;
    pub fn loop_variable(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[154].single(model, receiver)
    }
    pub fn seq_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[155].single(model, receiver)
    }
}

pub mod framed_concern_membership {
    use super::*;
    pub fn owned_concern(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[156].single(model, receiver)
    }
    pub fn referenced_concern(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[157].single(model, receiver)
    }
}

pub mod function {
    use super::*;
    pub fn expression(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[158].read(model, receiver)
    }
    pub fn result(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[159].single(model, receiver)
    }
}

pub mod if_action_usage {
    use super::*;
    pub fn else_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[160].single(model, receiver)
    }
    pub fn if_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[161].single(model, receiver)
    }
    pub fn then_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[162].single(model, receiver)
    }
}

pub mod import {
    use super::*;
    pub fn import_owning_namespace(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[163].single(model, receiver)
    }
    pub fn imported_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[164].single(model, receiver)
    }
}

pub mod include_use_case_usage {
    use super::*;
    pub fn use_case_included(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[165].single(model, receiver)
    }
}

pub mod instantiation_expression {
    use super::*;
    pub fn argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[166].read(model, receiver)
    }
    pub fn instantiated_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[167].single(model, receiver)
    }
}

pub mod interface_definition {
    use super::*;
    pub fn interface_end(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[168].read(model, receiver)
    }
}

pub mod interface_usage {
    use super::*;
    pub fn interface_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[169].read(model, receiver)
    }
}

pub mod intersecting {
    use super::*;
    pub fn intersecting_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[170].single(model, receiver)
    }
    pub fn type_intersected(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[171].single(model, receiver)
    }
}

pub mod invocation_expression {
    use super::*;
    pub fn operand(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[172].read(model, receiver)
    }
}

pub mod item_usage {
    use super::*;
    pub fn item_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[173].read(model, receiver)
    }
}

pub mod loop_action_usage {
    use super::*;
    pub fn body_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[174].single(model, receiver)
    }
}

pub mod membership {
    use super::*;
    pub fn member_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[175].single(model, receiver)
    }
    pub fn membership_owning_namespace(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[176].single(model, receiver)
    }
}

pub mod membership_import {
    use super::*;
    pub fn imported_membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[177].single(model, receiver)
    }
}

pub mod metadata_access_expression {
    use super::*;
    pub fn referenced_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[178].single(model, receiver)
    }
}

pub mod metadata_feature {
    use super::*;
    pub fn metaclass(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[179].single(model, receiver)
    }
}

pub mod metadata_usage {
    use super::*;
    pub fn metadata_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[180].single(model, receiver)
    }
}

pub mod multiplicity_range {
    use super::*;
    pub fn bound(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[181].read(model, receiver)
    }
    pub fn lower_bound(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[182].single(model, receiver)
    }
    pub fn upper_bound(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[183].single(model, receiver)
    }
}

pub mod namespace {
    use super::*;
    pub fn imported_membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[184].read(model, receiver)
    }
    pub fn member(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[185].read(model, receiver)
    }
    pub fn membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[186].read(model, receiver)
    }
    pub fn owned_import(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[187].read(model, receiver)
    }
    pub fn owned_member(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[188].read(model, receiver)
    }
    pub fn owned_membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[189].read(model, receiver)
    }
}

pub mod namespace_import {
    use super::*;
    pub fn imported_namespace(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[190].single(model, receiver)
    }
}

pub mod objective_membership {
    use super::*;
    pub fn owned_objective_requirement(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[191].single(model, receiver)
    }
}

pub mod occurrence_usage {
    use super::*;
    pub fn individual_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[192].single(model, receiver)
    }
    pub fn occurrence_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[193].read(model, receiver)
    }
}

pub mod owning_membership {
    use super::*;
    pub fn owned_member_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[194].single(model, receiver)
    }
}

pub mod package {
    use super::*;
    pub fn filter_condition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[195].read(model, receiver)
    }
}

pub mod parameter_membership {
    use super::*;
    pub fn owned_member_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[196].single(model, receiver)
    }
}

pub mod part_usage {
    use super::*;
    pub fn part_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[197].read(model, receiver)
    }
}

pub mod perform_action_usage {
    use super::*;
    pub fn performed_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[198].single(model, receiver)
    }
}

pub mod port_conjugation {
    use super::*;
    pub fn conjugated_port_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[199].single(model, receiver)
    }
    pub fn original_port_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[200].single(model, receiver)
    }
}

pub mod port_definition {
    use super::*;
    pub fn conjugated_port_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[201].single(model, receiver)
    }
}

pub mod port_usage {
    use super::*;
    pub fn port_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[202].read(model, receiver)
    }
}

pub mod redefinition {
    use super::*;
    pub fn redefined_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[203].single(model, receiver)
    }
    pub fn redefining_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[204].single(model, receiver)
    }
}

pub mod reference_subsetting {
    use super::*;
    pub fn referenced_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[205].single(model, receiver)
    }
    pub fn referencing_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[206].single(model, receiver)
    }
}

pub mod relationship {
    use super::*;
    pub fn owned_related_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[207].read(model, receiver)
    }
    pub fn owning_related_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[208].single(model, receiver)
    }
    pub fn related_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[209].read(model, receiver)
    }
    pub fn source(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[210].read(model, receiver)
    }
    pub fn target(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[211].read(model, receiver)
    }
}

pub mod rendering_definition {
    use super::*;
    pub fn rendering(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[212].read(model, receiver)
    }
}

pub mod rendering_usage {
    use super::*;
    pub fn rendering_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[213].single(model, receiver)
    }
}

pub mod requirement_constraint_membership {
    use super::*;
    pub fn owned_constraint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[214].single(model, receiver)
    }
    pub fn referenced_constraint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[215].single(model, receiver)
    }
}

pub mod requirement_definition {
    use super::*;
    pub fn actor_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[216].read(model, receiver)
    }
    pub fn assumed_constraint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[217].read(model, receiver)
    }
    pub fn framed_concern(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[218].read(model, receiver)
    }
    pub fn required_constraint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[219].read(model, receiver)
    }
    pub fn stakeholder_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[220].read(model, receiver)
    }
    pub fn subject_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[221].single(model, receiver)
    }
}

pub mod requirement_usage {
    use super::*;
    pub fn actor_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[222].read(model, receiver)
    }
    pub fn assumed_constraint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[223].read(model, receiver)
    }
    pub fn framed_concern(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[224].read(model, receiver)
    }
    pub fn required_constraint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[225].read(model, receiver)
    }
    pub fn requirement_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[226].single(model, receiver)
    }
    pub fn stakeholder_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[227].read(model, receiver)
    }
    pub fn subject_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[228].single(model, receiver)
    }
}

pub mod requirement_verification_membership {
    use super::*;
    pub fn owned_requirement(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[229].single(model, receiver)
    }
    pub fn verified_requirement(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[230].single(model, receiver)
    }
}

pub mod result_expression_membership {
    use super::*;
    pub fn owned_result_expression(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[231].single(model, receiver)
    }
}

pub mod satisfy_requirement_usage {
    use super::*;
    pub fn satisfied_requirement(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[232].single(model, receiver)
    }
    pub fn satisfying_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[233].single(model, receiver)
    }
}

pub mod send_action_usage {
    use super::*;
    pub fn payload_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[234].single(model, receiver)
    }
    pub fn receiver_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[235].single(model, receiver)
    }
    pub fn sender_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[236].single(model, receiver)
    }
}

pub mod specialization {
    use super::*;
    pub fn general(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[237].single(model, receiver)
    }
    pub fn owning_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[238].single(model, receiver)
    }
    pub fn specific(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[239].single(model, receiver)
    }
}

pub mod stakeholder_membership {
    use super::*;
    pub fn owned_stakeholder_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[240].single(model, receiver)
    }
}

pub mod state_definition {
    use super::*;
    pub fn do_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[241].single(model, receiver)
    }
    pub fn entry_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[242].single(model, receiver)
    }
    pub fn exit_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[243].single(model, receiver)
    }
    pub fn state(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[244].read(model, receiver)
    }
}

pub mod state_subaction_membership {
    use super::*;
    pub fn action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[245].single(model, receiver)
    }
}

pub mod state_usage {
    use super::*;
    pub fn do_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[246].single(model, receiver)
    }
    pub fn entry_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[247].single(model, receiver)
    }
    pub fn exit_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[248].single(model, receiver)
    }
    pub fn state_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[249].read(model, receiver)
    }
}

pub mod step {
    use super::*;
    pub fn behavior(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[250].read(model, receiver)
    }
    pub fn parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[251].read(model, receiver)
    }
}

pub mod subclassification {
    use super::*;
    pub fn owning_classifier(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[252].single(model, receiver)
    }
    pub fn subclassifier(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[253].single(model, receiver)
    }
    pub fn superclassifier(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[254].single(model, receiver)
    }
}

pub mod subject_membership {
    use super::*;
    pub fn owned_subject_parameter(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[255].single(model, receiver)
    }
}

pub mod subsetting {
    use super::*;
    pub fn owning_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[256].single(model, receiver)
    }
    pub fn subsetted_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[257].single(model, receiver)
    }
    pub fn subsetting_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[258].single(model, receiver)
    }
}

pub mod terminate_action_usage {
    use super::*;
    pub fn terminated_occurrence_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[259].single(model, receiver)
    }
}

pub mod textual_representation {
    use super::*;
    pub fn represented_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[260].single(model, receiver)
    }
}

pub mod transition_feature_membership {
    use super::*;
    pub fn transition_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[261].single(model, receiver)
    }
}

pub mod transition_usage {
    use super::*;
    pub fn effect_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[262].read(model, receiver)
    }
    pub fn guard_expression(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[263].read(model, receiver)
    }
    pub fn source(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[264].single(model, receiver)
    }
    pub fn succession(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[265].single(model, receiver)
    }
    pub fn target(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[266].single(model, receiver)
    }
    pub fn trigger_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[267].read(model, receiver)
    }
}

pub mod r#type {
    use super::*;
    pub fn differencing_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[268].read(model, receiver)
    }
    pub fn directed_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[269].read(model, receiver)
    }
    pub fn end_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[270].read(model, receiver)
    }
    pub fn feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[271].read(model, receiver)
    }
    pub fn feature_membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[272].read(model, receiver)
    }
    pub fn inherited_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[273].read(model, receiver)
    }
    pub fn inherited_membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[274].read(model, receiver)
    }
    pub fn input(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[275].read(model, receiver)
    }
    pub fn intersecting_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[276].read(model, receiver)
    }
    pub fn multiplicity(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[277].single(model, receiver)
    }
    pub fn output(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[278].read(model, receiver)
    }
    pub fn owned_conjugator(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[279].single(model, receiver)
    }
    pub fn owned_differencing(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[280].read(model, receiver)
    }
    pub fn owned_disjoining(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[281].read(model, receiver)
    }
    pub fn owned_end_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[282].read(model, receiver)
    }
    pub fn owned_feature(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[283].read(model, receiver)
    }
    pub fn owned_feature_membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[284].read(model, receiver)
    }
    pub fn owned_intersecting(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[285].read(model, receiver)
    }
    pub fn owned_specialization(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[286].read(model, receiver)
    }
    pub fn owned_unioning(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[287].read(model, receiver)
    }
    pub fn unioning_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[288].read(model, receiver)
    }
}

pub mod type_featuring {
    use super::*;
    pub fn feature_of_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[289].single(model, receiver)
    }
    pub fn featuring_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[290].single(model, receiver)
    }
    pub fn owning_feature_of_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[291].single(model, receiver)
    }
}

pub mod unioning {
    use super::*;
    pub fn type_unioned(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[292].single(model, receiver)
    }
    pub fn unioning_type(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[293].single(model, receiver)
    }
}

pub mod usage {
    use super::*;
    pub fn definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[294].read(model, receiver)
    }
    pub fn directed_usage(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[295].read(model, receiver)
    }
    pub fn nested_action(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[296].read(model, receiver)
    }
    pub fn nested_allocation(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[297].read(model, receiver)
    }
    pub fn nested_analysis_case(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[298].read(model, receiver)
    }
    pub fn nested_attribute(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[299].read(model, receiver)
    }
    pub fn nested_calculation(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[300].read(model, receiver)
    }
    pub fn nested_case(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[301].read(model, receiver)
    }
    pub fn nested_concern(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[302].read(model, receiver)
    }
    pub fn nested_connection(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[303].read(model, receiver)
    }
    pub fn nested_constraint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[304].read(model, receiver)
    }
    pub fn nested_enumeration(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[305].read(model, receiver)
    }
    pub fn nested_flow(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[306].read(model, receiver)
    }
    pub fn nested_interface(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[307].read(model, receiver)
    }
    pub fn nested_item(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[308].read(model, receiver)
    }
    pub fn nested_metadata(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[309].read(model, receiver)
    }
    pub fn nested_occurrence(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[310].read(model, receiver)
    }
    pub fn nested_part(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[311].read(model, receiver)
    }
    pub fn nested_port(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[312].read(model, receiver)
    }
    pub fn nested_reference(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[313].read(model, receiver)
    }
    pub fn nested_rendering(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[314].read(model, receiver)
    }
    pub fn nested_requirement(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[315].read(model, receiver)
    }
    pub fn nested_state(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[316].read(model, receiver)
    }
    pub fn nested_transition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[317].read(model, receiver)
    }
    pub fn nested_usage(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[318].read(model, receiver)
    }
    pub fn nested_use_case(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[319].read(model, receiver)
    }
    pub fn nested_verification_case(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[320].read(model, receiver)
    }
    pub fn nested_view(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[321].read(model, receiver)
    }
    pub fn nested_viewpoint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[322].read(model, receiver)
    }
    pub fn owning_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[323].single(model, receiver)
    }
    pub fn owning_usage(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[324].single(model, receiver)
    }
    pub fn usage(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[325].read(model, receiver)
    }
    pub fn variant(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[326].read(model, receiver)
    }
    pub fn variant_membership(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[327].read(model, receiver)
    }
}

pub mod use_case_definition {
    use super::*;
    pub fn included_use_case(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[328].read(model, receiver)
    }
}

pub mod use_case_usage {
    use super::*;
    pub fn included_use_case(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[329].read(model, receiver)
    }
    pub fn use_case_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[330].single(model, receiver)
    }
}

pub mod variant_membership {
    use super::*;
    pub fn owned_variant_usage(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[331].single(model, receiver)
    }
}

pub mod verification_case_definition {
    use super::*;
    pub fn verified_requirement(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[332].read(model, receiver)
    }
}

pub mod verification_case_usage {
    use super::*;
    pub fn verification_case_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[333].single(model, receiver)
    }
    pub fn verified_requirement(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[334].read(model, receiver)
    }
}

pub mod view_definition {
    use super::*;
    pub fn satisfied_viewpoint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[335].read(model, receiver)
    }
    pub fn view(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[336].read(model, receiver)
    }
    pub fn view_condition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[337].read(model, receiver)
    }
    pub fn view_rendering(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[338].single(model, receiver)
    }
}

pub mod view_rendering_membership {
    use super::*;
    pub fn owned_rendering(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[339].single(model, receiver)
    }
    pub fn referenced_rendering(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[340].single(model, receiver)
    }
}

pub mod view_usage {
    use super::*;
    pub fn exposed_element(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[341].read(model, receiver)
    }
    pub fn satisfied_viewpoint(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[342].read(model, receiver)
    }
    pub fn view_condition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[343].read(model, receiver)
    }
    pub fn view_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[344].single(model, receiver)
    }
    pub fn view_rendering(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[345].single(model, receiver)
    }
}

pub mod viewpoint_definition {
    use super::*;
    pub fn viewpoint_stakeholder(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[346].read(model, receiver)
    }
}

pub mod viewpoint_usage {
    use super::*;
    pub fn viewpoint_definition(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[347].single(model, receiver)
    }
    pub fn viewpoint_stakeholder(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Vec<Handle>> {
        READS[348].read(model, receiver)
    }
}

pub mod while_loop_action_usage {
    use super::*;
    pub fn until_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[349].single(model, receiver)
    }
    pub fn while_argument(model: &impl AsRef<Batch>, receiver: Handle) -> Result<Option<Handle>> {
        READS[350].single(model, receiver)
    }
}
