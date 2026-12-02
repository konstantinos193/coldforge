//! `<ActionForm>`: a form that posts to a server action.

use coldforge_view::{HtmlWriter, View};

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
/// `action` takes only an action, never a URL string, so a form cannot post somewhere nothing
/// answers.
#[allow(non_snake_case)]
#[must_use]
pub fn ActionForm<A: Action>(props: ActionFormProps<A>) -> View {
    let ActionFormProps {
        action: _,
        children,
    } = props;
    let mut out = HtmlWriter::new();
    out.raw(r#"<form method="post""#);
    out.attribute("action", A::PATH);
    out.raw(">");
    out.form_fields();
    out.view(children);
    out.raw("</form>");
    out.finish()
}

/// Props for [`ActionForm`].
#[derive(Clone, Debug)]
pub struct ActionFormProps<A: Action> {
    /// The action the form posts to: the name of an `#[action]` function.
    pub action: A,
    /// The form's fields and buttons.
    pub children: View,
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
            children: View::text("<fields>"),
        })
        .into_html();
        assert_eq!(
            html,
            r#"<form method="post" action="/_cf/action/0123456789abcdef">&lt;fields&gt;</form>"#
        );
    }

    #[test]
    fn keeps_a_slot_in_its_children() {
        let mut children = HtmlWriter::new();
        Children.render(&mut children);
        let form = ActionForm(ActionFormProps {
            action: Sign,
            children: children.finish(),
        });
        assert!(form.has_slot());
        assert_eq!(
            form.fill_slot(View::text("page")).into_html(),
            r#"<form method="post" action="/_cf/action/0123456789abcdef">page</form>"#
        );
    }
}
