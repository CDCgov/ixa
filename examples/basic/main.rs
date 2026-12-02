use ixa::prelude::*;

fn main() {
    let mut context = Context::new();
    context.init_random(42);

    context.add_plan(1.0, |context| {
        println!("The current time is {}", context.get_current_time());
    });

    context.execute();
}
