//! `<ActionForm>`: a form that posts to a server action.

use coldforge_view::{Attributes, HtmlWriter, SpreadAttributes, View};

use crate::Action;

/// A `<form method="post">` that posts to an `#[action]`.
///
/// ```ignore
/// view! {
///     <ActionForm action={sign}>
///         <input name="name" />
///         <button>"Sign"</button>
///     </ActionForm>
/// }
/// ```
///
/// It renders a plain HTML form, so it works with JavaScript off: the browser posts the fields
/// urlencoded, the action reads them with `Form<T>`, and the action's response (usually a
/// [`Redirect`](crate::Redirect)) is what the browser shows next.
///
/// When the page is sent, the form gets two hidden fields: the CSRF token, without which the
/// action refuses the post, and the page's URL, where [`Invalid`](crate::Invalid) renders again
/// and [`Redirect::back`](crate::Redirect::back) goes. Read errors and old input on the page with
/// [`FormState`](crate::FormState).
///
/// The form carries a `data-cf-form` attribute. On a page that loads the islands script, the
/// script posts the form with `fetch` instead of navigating and swaps in the page the server
/// answers with, so islands and the visitor's place on the page survive; anything it cannot show
/// is posted natively. Without that script nothing changes.
///
/// To keep one form out of that, so it always posts and loads the next page as a plain form
/// does, write `enhance={false}`.
///
/// `action` takes only an action, never a URL string, so a form cannot post somewhere nothing
/// answers.
///
/// For file inputs, add `files={true}`: the form is sent as `multipart/form-data`, and the action
/// reads it with [`Multipart`](crate::Multipart) instead of `Form<T>`.
#[allow(non_snake_case)]
#[must_use]
pub fn ActionForm<A: Action>(props: ActionFormProps<A>) -> View {
    let ActionFormProps {
        action: _,
        children,
        files,
        enhance,
        attributes,
    } = props;
    let mut out = HtmlWriter::new();
    out.raw(r#"<form method="post""#);
    out.attribute("action", A::PATH);
    if files {
        out.attribute("enctype", "multipart/form-data");
    }
    // The islands script finds the form by this, and posts it with `fetch`.
    if enhance {
        out.raw(" data-cf-form");
    }
    attributes
        .remove("method")
        .remove("action")
        .remove("enctype")
        .remove("data-cf-form")
        .render_attributes(&mut out);
    out.raw(">");
    out.form_fields();
    out.view(children);
    out.raw("</form>");
    out.finish()
}

/// Props for [`ActionForm`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ActionFormProps<A> {
    /// The action the form posts to: the name of an `#[action]` function.
    pub action: A,
    /// The form's fields and buttons.
    pub children: View,
    /// Send the form as `multipart/form-data`, for file inputs.
    pub files: bool,
    /// Whether the islands script may post the form without loading a page. `true` by default.
    pub enhance: bool,
    #[doc = "Additional form attributes. Protocol attributes cannot be overridden."]
    pub attributes: Attributes,
}

#[doc = "A form props builder that requires a typed action before build."]
#[must_use]
pub struct ActionFormPropsBuilder<A> {
    action: A,
    children: View,
    files: bool,
    enhance: bool,
    attributes: Attributes,
}

impl ActionFormProps<()> {
    #[doc(hidden)]
    pub fn __cf_builder() -> ActionFormPropsBuilder<()> {
        ActionFormPropsBuilder {
            action: (),
            children: View::empty(),
            files: false,
            enhance: true,
            attributes: Attributes::new(),
        }
    }
}

impl<A> ActionFormProps<A> {
    #[doc(hidden)]
    pub fn __cf_builder_from(self) -> ActionFormPropsBuilder<A> {
        let Self {
            action,
            children,
            files,
            enhance,
            attributes,
        } = self;
        ActionFormPropsBuilder {
            action,
            children,
            files,
            enhance,
            attributes,
        }
    }
}

impl<A> ActionFormPropsBuilder<A> {
    #[doc = "Set the action endpoint."]
    pub fn action<B: Action>(self, action: B) -> ActionFormPropsBuilder<B> {
        ActionFormPropsBuilder {
            action,
            children: self.children,
            files: self.files,
            enhance: self.enhance,
            attributes: self.attributes,
        }
    }

    #[doc = "Set form contents."]
    pub fn children(mut self, children: View) -> Self {
        self.children = children;
        self
    }

    /// Send the form as `multipart/form-data`, for file inputs.
    pub fn files(mut self, files: bool) -> Self {
        self.files = files;
        self
    }

    /// Whether the islands script may post the form without loading a page.
    pub fn enhance(mut self, enhance: bool) -> Self {
        self.enhance = enhance;
        self
    }

    #[doc = "Set the form's CSS class."]
    pub fn class(mut self, class: String) -> Self {
        self.attributes = self.attributes.set("class", class);
        self
    }

    #[doc = "Set the form's ID."]
    pub fn id(mut self, id: String) -> Self {
        self.attributes = self.attributes.set("id", id);
        self
    }

    #[doc = "Set additional attributes."]
    pub fn attributes(mut self, attributes: Attributes) -> Self {
        self.attributes = attributes;
        self
    }
}

impl<A: Action> ActionFormPropsBuilder<A> {
    #[doc = "Build a form with its typed action and optional attributes."]
    pub fn __cf_build(self) -> ActionFormProps<A> {
        ActionFormProps {
            action: self.action,
            children: self.children,
            files: self.files,
            enhance: self.enhance,
            attributes: self.attributes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Children;
    use coldforge_view::Render;

    #[derive(Clone, Copy, Debug)]
    struct Sign;

    impl Action for Sign {
        const NAME: &'static str = "sign";
        const PATH: &'static str = "/_cf/action/0123456789abcdef";
    }

    #[test]
    fn renders_a_post_form_to_the_action() {
        let html = ActionForm(ActionFormProps {
            action: Sign,
            files: false,
            enhance: true,
            attributes: Attributes::new(),
            children: View::text("<fields>"),
        })
        .into_html();
        assert_eq!(
            html,
            r#"<form method="post" action="/_cf/action/0123456789abcdef" data-cf-form>&lt;fields&gt;</form>"#
        );
    }

    #[test]
    fn files_send_the_form_as_multipart() {
        let html = ActionForm(ActionFormProps {
            action: Sign,
            files: true,
            enhance: true,
            attributes: Attributes::new().set("enctype", "text/plain"),
            children: View::empty(),
        })
        .into_html();
        assert_eq!(
            html,
            r#"<form method="post" action="/_cf/action/0123456789abcdef" enctype="multipart/form-data" data-cf-form></form>"#
        );
    }

    #[test]
    fn a_form_that_is_not_enhanced_is_left_to_the_browser() {
        let html = ActionForm(ActionFormProps {
            action: Sign,
            files: false,
            enhance: false,
            attributes: Attributes::new().set("data-cf-form", ""),
            children: View::empty(),
        })
        .into_html();
        assert_eq!(
            html,
            r#"<form method="post" action="/_cf/action/0123456789abcdef"></form>"#
        );
    }

    #[test]
    fn keeps_a_slot_in_its_children() {
        let mut children = HtmlWriter::new();
        Children.render(&mut children);
        let form = ActionForm(ActionFormProps {
            action: Sign,
            files: false,
            enhance: true,
            attributes: Attributes::new(),
            children: children.finish(),
        });
        assert!(form.has_slot());
        assert_eq!(
            form.fill_slot(View::text("page")).into_html(),
            r#"<form method="post" action="/_cf/action/0123456789abcdef" data-cf-form>page</form>"#
        );
    }
}
