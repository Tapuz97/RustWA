import { useRef, useState, type ClipboardEvent, type ComponentType } from "react";
import { Command } from "cmdk";
import { getTimezone } from "countries-and-timezones";
import { Check, ChevronDown, Globe, Search } from "lucide-react";
import PhoneInput, { getCountries, getCountryCallingCode, parsePhoneNumber, type Country } from "react-phone-number-input";
import flags from "react-phone-number-input/flags";
import labels from "react-phone-number-input/locale/en";
import "react-phone-number-input/style.css";
import type { Deployment } from "@/api";
import { Loading, useResource } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";

const supportedCountries = new Set(getCountries());

const regionOptions: CountryOption[] = [
  { label: "Automatic" },
  ...getCountries()
    .map(value => ({ value, label: labels[value] }))
    .sort((a, b) => a.label.localeCompare(b.label, "en")),
];

export function browserCountry(): Country | undefined {
  const regions: Country[] = [];
  let likely: Country | undefined;
  for (const locale of navigator.languages.length ? navigator.languages : [navigator.language]) {
    try {
      const language = new Intl.Locale(locale);
      const region = language.region as Country | undefined;
      if (region && supportedCountries.has(region)) regions.push(region);
      const inferred = language.maximize().region as Country | undefined;
      if (!likely && inferred && supportedCountries.has(inferred)) likely = inferred;
    } catch { /* Try the next browser language. */ }
  }

  // English is often a browser default. The device time zone is a better
  // location signal, and a regional locale can disambiguate shared zones.
  const zone = getTimezone(Intl.DateTimeFormat().resolvedOptions().timeZone);
  const zoneCountries: readonly string[] = zone?.countries ?? [];
  const countries = zoneCountries.filter((code): code is Country => supportedCountries.has(code as Country));
  if (countries.length) return regions.find(region => countries.includes(region)) ?? countries[0];

  return regions[0] ?? likely;
}

type CountryOption = { value?: Country; label: string; divider?: boolean };
type CountrySelectProps = {
  regionId?: string;
  value?: Country;
  options: CountryOption[];
  onChange: (country?: Country) => void;
  iconComponent: ComponentType<{country?: Country; label?: string}>;
  disabled?: boolean;
  readOnly?: boolean;
};

function countryLabel(option: CountryOption) {
  return option.value ? `${option.label} (+${getCountryCallingCode(option.value)})` : option.label;
}

function CountrySelector({value,options,onChange,iconComponent:Icon,disabled,readOnly,regionId}: CountrySelectProps) {
  const [open,setOpen]=useState(false);
  const selecting=useRef(false);
  const selected=options.find(option=>!option.divider&&option.value===value);
  const label=selected ? countryLabel(selected) : "International";
  function select(option: CountryOption) {
    selecting.current=!regionId;
    setOpen(false);
    onChange(option.value);
  }
  return <Popover open={open} onOpenChange={setOpen}>
    <PopoverTrigger asChild>
      <Button type="button" id={regionId} variant={regionId ? "outline" : "ghost"} disabled={disabled||readOnly}
        className={regionId ? "h-[42px] w-full min-w-0 px-3" : "phone-country-trigger"}
        aria-label={`${regionId ? "Default region" : "Country code"}: ${label}`}>
        <span className="phone-country-flag" aria-hidden="true"><Icon country={value} label={selected?.label}/></span>
        {regionId && <span className="min-w-0 flex-1 truncate text-left">{label}</span>}
        <ChevronDown aria-hidden="true"/>
      </Button>
    </PopoverTrigger>
    <PopoverContent align="start" sideOffset={6} className="phone-country-popover p-0" aria-label={regionId ? "Select default region" : "Select country code"}
      onCloseAutoFocus={event=>{if(selecting.current){event.preventDefault();selecting.current=false;}}}>
      <Command label="Country codes" className="phone-country-command">
        <div className="phone-country-search"><Search aria-hidden="true"/><Command.Input placeholder="Search countries" aria-label="Search countries" autoFocus/></div>
        <Command.List className="phone-country-list">
          <Command.Empty className="phone-country-empty">No matching countries.</Command.Empty>
          <Command.Group>
            {options.filter(option=>!option.divider).map(option=><Command.Item key={option.value||"international"} value={countryLabel(option)} keywords={option.value?[option.value,getCountryCallingCode(option.value)]:[]} onSelect={()=>select(option)} className="phone-country-option">
              <span className="phone-country-flag" aria-hidden="true"><Icon country={option.value} label={option.label}/></span>
              <span>{countryLabel(option)}</span>
              {option.value===value&&<Check className="phone-country-check" aria-label="Current country"/>}
            </Command.Item>)}
          </Command.Group>
        </Command.List>
      </Command>
    </PopoverContent>
  </Popover>;
}

function RegionIcon({country, label}: {country?: Country; label?: string}) {
  const Flag = country && flags[country];
  return Flag ? <Flag title={label || ""}/> : <Globe/>;
}

export function DefaultRegionField({id, value, onChange, disabled}: {
  id: string;
  value: string;
  onChange: (value: string) => void;
  disabled?: boolean;
}) {
  return <CountrySelector regionId={id} options={regionOptions} iconComponent={RegionIcon} disabled={disabled}
    value={regionOptions.find(option => option.value === value)?.value}
    onChange={country => onChange(country || "")}/>;
}

type PhoneNumberFieldProps = {
  id: string;
  value: string;
  onChange: (value: string) => void;
  required?: boolean;
  invalid?: boolean;
};

export function PhoneNumberField(props: PhoneNumberFieldProps) {
  const { data, loading } = useResource<Deployment>("/api/v1/settings");
  const [automatic] = useState(browserCountry);
  const configured = data?.default_country as Country | undefined;
  if (loading) return <Loading/>;
  const initialCountry = configured && supportedCountries.has(configured) ? configured : automatic;
  return <PhoneField {...props} initialCountry={initialCountry}/>;
}

function PhoneField({id,value,onChange,required,invalid,initialCountry}: PhoneNumberFieldProps & {initialCountry?: Country}) {
  const countryRef=useRef(initialCountry);
  return <PhoneInput id={id} defaultCountry={initialCountry} international countryCallingCodeEditable={false} countrySelectComponent={CountrySelector} flags={flags}
    value={value||undefined} onChange={number=>onChange(number||"")} onCountryChange={country=>{countryRef.current=country;}}
    numberInputProps={{"aria-invalid":invalid||undefined}}
    placeholder="Phone number" required={required} autoComplete="tel" onPaste={(event:ClipboardEvent<HTMLInputElement>)=>{
      const pasted=event.clipboardData.getData("text").trim();
      const parsed=parsePhoneNumber(pasted,countryRef.current);
      if(parsed?.isPossible()) {event.preventDefault();onChange(parsed.number);}
    }}/>
}

export function normalizedPhone(value:string) {
  const parsed=parsePhoneNumber(value);
  return parsed?.number || value;
}
