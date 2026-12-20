//! Name sets behind Go's type-only import elision (tsstrip/elide.go).
//!
//! Go compares token spellings: a binding is elided when some name token
//! outside import declarations spells it (`mentioned`) but no token of the
//! value code left after erasing types does (`used`). Both sets over-approximate
//! references (a property key counts), which only keeps bindings.

use std::collections::HashSet;

use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;

pub(crate) struct NameSets<'a> {
    pub names: HashSet<&'a str>,
    pub jsx: bool,
}

/// Collects name spellings. With `values_only`, type positions and other
/// TypeScript-only syntax are skipped, as Go's erased tokens are.
struct Collector<'a> {
    values_only: bool,
    names: HashSet<&'a str>,
    jsx: bool,
}

pub(crate) fn mentioned_names<'a>(program: &Program<'a>) -> HashSet<&'a str> {
    let mut c = Collector {
        values_only: false,
        names: HashSet::new(),
        jsx: false,
    };
    c.visit_program(program);
    c.names
}

pub(crate) fn value_names<'a>(program: &Program<'a>) -> NameSets<'a> {
    let mut c = Collector {
        values_only: true,
        names: HashSet::new(),
        jsx: false,
    };
    c.visit_program(program);
    NameSets {
        names: c.names,
        jsx: c.jsx,
    }
}

impl<'a> Visit<'a> for Collector<'a> {
    fn visit_identifier_name(&mut self, it: &IdentifierName<'a>) {
        self.names.insert(it.name.as_str());
    }
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.names.insert(it.name.as_str());
    }
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.names.insert(it.name.as_str());
    }
    fn visit_label_identifier(&mut self, it: &LabelIdentifier<'a>) {
        self.names.insert(it.name.as_str());
    }
    fn visit_jsx_identifier(&mut self, it: &JSXIdentifier<'a>) {
        self.names.insert(it.name.as_str());
    }
    fn visit_jsx_element(&mut self, it: &JSXElement<'a>) {
        self.jsx = true;
        walk::walk_jsx_element(self, it);
    }
    fn visit_jsx_fragment(&mut self, it: &JSXFragment<'a>) {
        self.jsx = true;
        walk::walk_jsx_fragment(self, it);
    }

    // Import declarations are skipped by both sets.
    fn visit_import_declaration(&mut self, _it: &ImportDeclaration<'a>) {}
    fn visit_ts_import_equals_declaration(&mut self, _it: &TSImportEqualsDeclaration<'a>) {}

    // Type positions and declarations without runtime code.
    fn visit_ts_type_annotation(&mut self, it: &TSTypeAnnotation<'a>) {
        if !self.values_only {
            walk::walk_ts_type_annotation(self, it);
        }
    }
    fn visit_ts_type(&mut self, it: &TSType<'a>) {
        if !self.values_only {
            walk::walk_ts_type(self, it);
        }
    }
    fn visit_ts_type_parameter_declaration(&mut self, it: &TSTypeParameterDeclaration<'a>) {
        if !self.values_only {
            walk::walk_ts_type_parameter_declaration(self, it);
        }
    }
    fn visit_ts_type_parameter_instantiation(&mut self, it: &TSTypeParameterInstantiation<'a>) {
        if !self.values_only {
            walk::walk_ts_type_parameter_instantiation(self, it);
        }
    }
    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        if !self.values_only {
            walk::walk_ts_interface_declaration(self, it);
        }
    }
    fn visit_ts_type_alias_declaration(&mut self, it: &TSTypeAliasDeclaration<'a>) {
        if !self.values_only {
            walk::walk_ts_type_alias_declaration(self, it);
        }
    }
    fn visit_ts_class_implements(&mut self, it: &TSClassImplements<'a>) {
        if !self.values_only {
            walk::walk_ts_class_implements(self, it);
        }
    }
    fn visit_ts_index_signature(&mut self, it: &TSIndexSignature<'a>) {
        if !self.values_only {
            walk::walk_ts_index_signature(self, it);
        }
    }
    fn visit_ts_this_parameter(&mut self, it: &TSThisParameter<'a>) {
        if !self.values_only {
            walk::walk_ts_this_parameter(self, it);
        }
    }
    fn visit_ts_external_module_declaration(&mut self, it: &TSExternalModuleDeclaration<'a>) {
        if !self.values_only {
            walk::walk_ts_external_module_declaration(self, it);
        }
    }
    fn visit_ts_global_declaration(&mut self, it: &TSGlobalDeclaration<'a>) {
        if !self.values_only {
            walk::walk_ts_global_declaration(self, it);
        }
    }
    fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'a>) {
        if !(self.values_only && it.declare) {
            walk::walk_ts_namespace_declaration(self, it);
        }
    }
    fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
        if !(self.values_only && it.declare) {
            walk::walk_ts_enum_declaration(self, it);
        }
    }
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if !(self.values_only && it.declare) {
            walk::walk_variable_declaration(self, it);
        }
    }
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        // Overload signatures and `declare function` have no body.
        if !(self.values_only && (it.declare || it.body.is_none())) {
            walk::walk_function(self, it, flags);
        }
    }
    fn visit_class(&mut self, it: &Class<'a>) {
        if !(self.values_only && it.declare) {
            walk::walk_class(self, it);
        }
    }
    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        if !(self.values_only && (it.declare || it.r#type.is_abstract())) {
            walk::walk_property_definition(self, it);
        }
    }
    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        if !(self.values_only && (it.r#type.is_abstract() || it.value.body.is_none())) {
            walk::walk_method_definition(self, it);
        }
    }
    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        if !(self.values_only && it.export_kind.is_type()) {
            walk::walk_export_named_declaration(self, it);
        }
    }
    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        if !(self.values_only && it.export_kind.is_type()) {
            walk::walk_export_from_declaration(self, it);
        }
    }
    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        if !(self.values_only && it.export_kind.is_type()) {
            walk::walk_export_all_declaration(self, it);
        }
    }
    fn visit_export_specifier(&mut self, it: &ExportSpecifier<'a>) {
        if !(self.values_only && it.export_kind.is_type()) {
            walk::walk_export_specifier(self, it);
        }
    }
}
