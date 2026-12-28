//! Small constructors for the JavaScript the client compiler generates.
//!
//! Everything is built as oxc AST in the module's arena and printed with
//! oxc_codegen; generated nodes carry an empty span.

use oxc_allocator::{Allocator, ArenaBox, ArenaVec, GetAllocator};
use oxc_ast::ast::*;
use oxc_ast::builder::{AstBuilder, GetAstBuilder};
use oxc_span::SPAN;
use oxc_str::{Ident, JSStr};

/// The arena and node builder of one module.
pub struct Gen<'a> {
    ast: AstBuilder<'a>,
}

impl<'a> GetAstBuilder<'a> for Gen<'a> {
    type Builder = AstBuilder<'a>;
    fn builder(&self) -> &AstBuilder<'a> {
        &self.ast
    }
}

impl<'a> GetAllocator<'a> for Gen<'a> {
    fn allocator(&self) -> &'a Allocator {
        self.ast.allocator()
    }
}

impl<'a> Gen<'a> {
    pub fn new(alloc: &'a Allocator) -> Self {
        Gen {
            ast: AstBuilder::new(alloc),
        }
    }

    pub fn alloc(&self) -> &'a Allocator {
        self.ast.allocator()
    }

    pub fn ident(&self, name: &str) -> Ident<'a> {
        Ident::from_str_in(name, self)
    }

    pub fn vec<T>(&self) -> ArenaVec<'a, T> {
        ArenaVec::new_in(self)
    }

    pub fn vec_from<T>(&self, items: impl IntoIterator<Item = T>) -> ArenaVec<'a, T> {
        ArenaVec::from_iter_in(items, self)
    }

    pub fn boxed<T>(&self, v: T) -> ArenaBox<'a, T> {
        ArenaBox::new_in(v, self)
    }

    /// A reference to `name`.
    pub fn id(&self, name: &str) -> Expression<'a> {
        Expression::new_identifier(SPAN, self.ident(name), self)
    }

    pub fn str(&self, s: &str) -> Expression<'a> {
        Expression::new_string_literal(SPAN, JSStr::from_str_in(s, self), None, self)
    }

    pub fn num(&self, n: f64) -> Expression<'a> {
        Expression::new_numeric_literal(SPAN, n, None, self)
    }

    pub fn bool(&self, b: bool) -> Expression<'a> {
        Expression::new_boolean_literal(SPAN, b, self)
    }

    pub fn null(&self) -> Expression<'a> {
        Expression::new_null_literal(SPAN, self)
    }

    pub fn undefined(&self) -> Expression<'a> {
        Expression::new_void_0(SPAN, self)
    }

    pub fn call(&self, callee: Expression<'a>, args: Vec<Expression<'a>>) -> Expression<'a> {
        let args = self.vec_from(args.into_iter().map(Argument::from));
        Expression::new_call_expression(SPAN, callee, None, args, false, self)
    }

    /// `object.name`, or `object["name"]` when the name is no identifier.
    pub fn member(&self, object: Expression<'a>, name: &str) -> Expression<'a> {
        if !is_identifier_name(name) {
            return self.computed(object, self.str(name));
        }
        let prop = IdentifierName::new(SPAN, self.ident(name), self);
        Expression::new_static_member_expression(SPAN, object, prop, false, self)
    }

    /// `object[key]`
    pub fn computed(&self, object: Expression<'a>, key: Expression<'a>) -> Expression<'a> {
        Expression::new_computed_member_expression(SPAN, object, key, false, self)
    }

    pub fn index(&self, object: Expression<'a>, i: f64) -> Expression<'a> {
        let key = self.num(i);
        Expression::new_computed_member_expression(SPAN, object, key, false, self)
    }

    pub fn array(&self, items: Vec<Expression<'a>>) -> Expression<'a> {
        let items = self.vec_from(items.into_iter().map(ArrayExpressionElement::from));
        Expression::new_array_expression(SPAN, items, self)
    }

    pub fn params(&self, names: &[&str]) -> ArenaBox<'a, FormalParameters<'a>> {
        let items = self.vec_from(names.iter().map(|n| {
            let pat = BindingPattern::new_binding_identifier(SPAN, self.ident(n), self);
            FormalParameter::new_plain(SPAN, pat, self)
        }));
        FormalParameters::boxed(
            SPAN,
            FormalParameterKind::ArrowFormalParameters,
            items,
            None,
            self,
        )
    }

    /// `(params) => body`
    pub fn arrow(&self, params: &[&str], body: Expression<'a>) -> Expression<'a> {
        Expression::new_arrow_function_expression(
            SPAN,
            false,
            None,
            self.params(params),
            None,
            ArrowFunctionBody::from(body),
            self,
        )
    }

    /// `(params) => { stmts }`
    pub fn arrow_block(&self, params: &[&str], stmts: Vec<Statement<'a>>) -> Expression<'a> {
        let body = FunctionBody::boxed(SPAN, self.vec(), self.vec_from(stmts), self);
        Expression::new_arrow_function_expression(
            SPAN,
            false,
            None,
            self.params(params),
            None,
            ArrowFunctionBody::FunctionBody(body),
            self,
        )
    }

    pub fn object(&self, props: Vec<ObjectPropertyKind<'a>>) -> Expression<'a> {
        Expression::new_object_expression(SPAN, self.vec_from(props), self)
    }

    pub fn key(&self, name: &str) -> PropertyKey<'a> {
        if is_identifier_name(name) {
            PropertyKey::new_static_identifier(SPAN, self.ident(name), self)
        } else {
            PropertyKey::new_static_string_literal(SPAN, JSStr::from_str_in(name, self), None, self)
        }
    }

    /// `key: value`
    pub fn prop(&self, name: &str, value: Expression<'a>) -> ObjectPropertyKind<'a> {
        ObjectPropertyKind::new_object_property(SPAN, self.key(name), value, false, self)
    }

    /// `get key() { return value; }`
    pub fn getter(&self, name: &str, value: Expression<'a>) -> ObjectPropertyKind<'a> {
        let body = FunctionBody::boxed(SPAN, self.vec(), self.vec_from([self.ret(value)]), self);
        let params = FormalParameters::boxed(
            SPAN,
            FormalParameterKind::FormalParameter,
            self.vec(),
            None,
            self,
        );
        let f = Function::boxed(
            SPAN,
            FunctionType::FunctionExpression,
            None,
            false,
            false,
            false,
            None,
            None,
            params,
            None,
            Some(body),
            self,
        );
        ObjectPropertyKind::new_method_property(
            SPAN,
            ObjectMethodKind::Get,
            self.key(name),
            f,
            self,
        )
    }

    pub fn ret(&self, e: Expression<'a>) -> Statement<'a> {
        Statement::new_return_statement(SPAN, Some(e), self)
    }

    pub fn expr_stmt(&self, e: Expression<'a>) -> Statement<'a> {
        Statement::new_expression_statement(SPAN, e, self)
    }

    pub fn binding(&self, name: &str) -> BindingPattern<'a> {
        BindingPattern::new_binding_identifier(SPAN, self.ident(name), self)
    }

    pub fn declare(
        &self,
        kind: VariableDeclarationKind,
        id: BindingPattern<'a>,
        init: Expression<'a>,
    ) -> Statement<'a> {
        let d = VariableDeclarator::new(SPAN, id, None, Some(init), false, self);
        Statement::new_variable_declaration(SPAN, kind, self.vec_from([d]), false, self)
    }

    /// `[a, b]` as a binding pattern.
    pub fn array_pattern(&self, names: &[&str]) -> BindingPattern<'a> {
        let elems = self.vec_from(
            names
                .iter()
                .map(|n| ArrayPatternElement::from(self.binding(n))),
        );
        BindingPattern::new_array_pattern(SPAN, elems, None, self)
    }

    /// `const name = init`
    pub fn const_decl(&self, name: &str, init: Expression<'a>) -> Statement<'a> {
        self.declare(VariableDeclarationKind::Const, self.binding(name), init)
    }

    /// `import { imported as local, ... } from source`
    pub fn import(&self, source: &str, names: &[(&str, &str)]) -> Statement<'a> {
        let specs = self.vec_from(names.iter().map(|(imported, local)| {
            ImportDeclarationSpecifier::new_import_specifier(
                SPAN,
                ModuleExportName::new_identifier_name(SPAN, self.ident(imported), self),
                BindingIdentifier::new(SPAN, self.ident(local), self),
                ImportOrExportKind::Value,
                self,
            )
        }));
        let decl = ImportDeclaration::boxed(
            SPAN,
            Some(specs),
            StringLiteral::new(SPAN, JSStr::from_str_in(source, self), None, self),
            None,
            None,
            ImportOrExportKind::Value,
            self,
        );
        Statement::ImportDeclaration(decl)
    }
}

/// Whether `s` can be written as an identifier property key.
pub fn is_identifier_name(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c == '_' || c == '$' || c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c == '_' || c == '$' || c.is_ascii_alphanumeric())
}
