use gchimp::modules::mdldsc::compile_map;

use tracing::error;

use super::*;

pub struct MdlDSC;
impl Cli for MdlDSC {
    fn name(&self) -> &'static str {
        "mdldsc"
    }

    // .map file
    fn cli(&self) -> CliRes {
        let args: Vec<String> = std::env::args().skip(2).collect();

        if args.len() != 1 {
            self.cli_help();
            return CliRes::Err;
        }

        let map_path = &args[0];

        if let Err(err) = compile_map(map_path) {
            error!("{}", err);
            return CliRes::Err;
        }

        CliRes::Ok
    }

    fn cli_help(&self) {
        println!(
            "\
Direct shadow as a model. You know how to use it.

./gchimp {} <.map>
",
            self.name(),
        )
    }
}
